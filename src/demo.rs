//! Animated preview for the Settings window: what one option does with one value.
//! A scene is data (`scene`), one renderer draws its steps, and Core Animation loops them.

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{NSAccessibility, NSTextField, NSView, NSWorkspace};
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{CGColor, CGMutablePath};
use objc2_foundation::{NSArray, NSNumber, NSString};
use objc2_quartz_core::{
    CAKeyframeAnimation, CALayer, CAMediaTiming, CAShapeLayer, CATextLayer, CATransaction,
    kCAAlignmentCenter, kCAAlignmentLeft, kCATruncationEnd, kCATruncationMiddle,
    kCATruncationStart,
};

use crate::keys::ACTIONS;
use crate::panel::{MenuIcon, Style, Truncation, rect};
use crate::tr;

const WIDTH: f64 = 400.0;
const HEIGHT: f64 = 160.0;
/// Retina; a 1x screen scales it down.
const SCALE: f64 = 2.0;
const GLIDE: f64 = 0.45;

/// (Thai, English), resolved with `tr` only when drawn.
type Text = (&'static str, &'static str);
type Rgb = (u8, u8, u8);

const NONE: Text = ("", "");
const PRESS: Text = ("กด ⌘Tab", "Press ⌘Tab");
const RELEASE: Text = ("ปล่อย ⌘", "Release ⌘");
const CLICK: Text = ("คลิก", "Click");
const HOVER: Text = ("ชี้เมาส์", "Point");

const BLUE: Rgb = (59, 125, 224);
const RED: Rgb = (217, 83, 74);
const GREEN: Rgb = (63, 155, 98);
const ORANGE: Rgb = (204, 132, 34);
const WHITE: Rgb = (255, 255, 255);
const BLACK: Rgb = (17, 17, 17);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Win {
    app: Text,
    title: Text,
    both: Text,
    color: Rgb,
}

const DOC: Win = Win {
    app: ("Pages", "Pages"),
    title: ("รายงาน", "Report"),
    both: ("Pages - รายงาน", "Pages - Report"),
    color: BLUE,
};
const CAL: Win = Win {
    app: ("ปฏิทิน", "Calendar"),
    title: ("มกราคม", "January"),
    both: ("ปฏิทิน - มกราคม", "Calendar - January"),
    color: RED,
};
const PHOTO: Win = Win {
    app: ("รูปภาพ", "Photos"),
    title: ("ทะเล", "Beach"),
    both: ("รูปภาพ - ทะเล", "Photos - Beach"),
    color: GREEN,
};
const NOTE: Win = Win {
    title: ("บันทึก", "Notes"),
    both: ("Pages - บันทึก", "Pages - Notes"),
    ..DOC
};
const MAIL: Win = Win {
    app: ("เมล", "Mail"),
    title: ("กล่องเข้า", "Inbox"),
    both: ("เมล - กล่องเข้า", "Mail - Inbox"),
    color: ORANGE,
};
const LONG: [Text; 3] = [
    (
        "รายงานประจำปีฉบับสมบูรณ์ 2027",
        "Annual report, final draft 2027",
    ),
    ("ตารางประชุมทีมเดือนมกราคม", "Team meeting plan for January"),
    ("ภาพถ่ายทะเลช่วงวันหยุดยาว", "Beach holiday photos, day one"),
];

#[derive(Clone, Debug, PartialEq)]
struct Tile {
    name: Text,
    color: Rgb,
    /// Word over the picture: why this window is special.
    tag: Text,
    /// Status icons, one glyph each.
    icons: Vec<&'static str>,
    /// Notification badge on the app icon.
    count: &'static str,
    buttons: bool,
}

fn tile(win: Win) -> Tile {
    Tile {
        name: win.title,
        color: win.color,
        tag: NONE,
        icons: Vec::new(),
        count: "",
        buttons: false,
    }
}

fn tiles(wins: &[Win]) -> Vec<Tile> {
    wins.iter().copied().map(tile).collect()
}

#[derive(Clone, Debug, PartialEq)]
struct Panel {
    style: Style,
    /// Size factor.
    k: f64,
    light: bool,
    /// Center, from the top left of the scene.
    at: (f64, f64),
    tiles: Vec<Tile>,
    selected: usize,
    truncation: Truncation,
    search: bool,
    ramp: Option<Ramp>,
}

/// An opacity change at the start of a step; `still` is what a still picture shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Ramp {
    from: f64,
    to: f64,
    still: f64,
}

fn panel(tiles: Vec<Tile>) -> Panel {
    let selected = 1.min(tiles.len().saturating_sub(1));
    Panel {
        style: Style::Thumbnails,
        k: 1.0,
        light: false,
        at: (WIDTH / 2.0, 70.0),
        tiles,
        selected,
        truncation: Truncation::End,
        search: false,
        ramp: None,
    }
}

type Area = (f64, f64, f64, f64);

impl Panel {
    /// The panel and its tiles, from the top left of the scene.
    fn layout(&self) -> (Area, Vec<Area>) {
        let k = self.k;
        let count = self.tiles.len() as f64;
        let (pad, gap) = (8.0, 5.0);
        let field = if self.search { 22.0 } else { 0.0 };
        let (w, h) = match self.style {
            Style::Thumbnails => (80.0 * k, 66.0 * k),
            Style::AppIcons => (62.0 * k, 60.0 * k),
            Style::Titles => (170.0 * k, (22.0 * k).max(19.0)),
        };
        let (pw, ph) = match self.style {
            Style::Titles => (w, count * (h + 2.0) - 2.0),
            _ => (count * (w + gap) - gap, h),
        };
        let (x, y) = (
            (self.at.0 - pw / 2.0 - pad).round(),
            (self.at.1 - (ph + field) / 2.0 - pad).round(),
        );
        let tile = |i: usize| {
            let i = i as f64;
            match self.style {
                Style::Titles => (x + pad, y + pad + field + i * (h + 2.0), w, h),
                _ => (x + pad + i * (w + gap), y + pad + field, w, h),
            }
        };
        (
            (x, y, pw + 2.0 * pad, ph + field + 2.0 * pad),
            (0..self.tiles.len()).map(tile).collect(),
        )
    }

    /// A point on a tile, for the cursor.
    fn point(&self, index: usize) -> (f64, f64) {
        let (x, y, w, h) = self.layout().1[index];
        (x + w * 0.6, y + h * 0.65)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Window {
    area: Area,
    color: Rgb,
    focused: bool,
}

fn window(x: f64, y: f64, color: Rgb) -> Window {
    Window {
        area: (x, y, 80.0, 36.0),
        color,
        focused: false,
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Desk {
    area: Area,
    label: Text,
    light: bool,
    menubar: bool,
    /// A taller menu bar showing this choice of rustab's icon.
    icon: Option<MenuIcon>,
    windows: Vec<Window>,
}

fn desk(area: Area) -> Desk {
    Desk {
        area,
        label: NONE,
        light: false,
        menubar: false,
        icon: None,
        windows: Vec::new(),
    }
}

fn two_desks(first: Text, second: Text) -> Vec<Desk> {
    let mut left = desk((0.0, 0.0, 198.0, HEIGHT));
    let mut right = desk((202.0, 0.0, 198.0, HEIGHT));
    (left.label, right.label) = (first, second);
    vec![left, right]
}

/// A trackpad under the panel; the fingers move along the axis from one offset to another.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Pad {
    /// 0 lifted.
    fingers: u8,
    vertical: bool,
    from: f64,
    to: f64,
}

#[derive(Clone, Debug, PartialEq)]
struct Step {
    seconds: f64,
    caption: Text,
    clock: Text,
    cursor: (f64, f64),
    panels: Vec<Panel>,
    /// Windows that come forward, and the selected window's preview.
    windows: Vec<Window>,
    preview: Option<(Window, Option<Ramp>)>,
    pad: Option<Pad>,
}

#[derive(Clone, Debug, PartialEq)]
struct Scene {
    desks: Vec<Desk>,
    steps: Vec<Step>,
    /// The step that stands for the scene when nothing moves.
    still: usize,
    /// Where the pointer was before that step, drawn faint on the still picture.
    trail: Option<(f64, f64)>,
}

fn step(seconds: f64, caption: Text, panels: Vec<Panel>) -> Step {
    Step {
        seconds,
        caption,
        clock: NONE,
        cursor: (22.0, 116.0),
        panels,
        windows: Vec::new(),
        preview: None,
        pad: None,
    }
}

/// Where the chosen window lands.
fn chosen(color: Rgb) -> Window {
    Window {
        area: (140.0, 40.0, 120.0, 76.0),
        color,
        focused: true,
    }
}

fn released(panel: &Panel) -> Step {
    let mut done = step(1.3, RELEASE, Vec::new());
    done.windows
        .extend(panel.tiles.get(panel.selected).map(|t| chosen(t.color)));
    done
}

/// Closed, ⌘Tab, release.
fn basic(panels: Vec<Panel>) -> Scene {
    let done = released(&panels[0]);
    Scene {
        desks: vec![desk((0.0, 0.0, WIDTH, HEIGHT))],
        steps: vec![step(0.6, NONE, Vec::new()), step(1.4, PRESS, panels), done],
        still: 1,
        trail: None,
    }
}

/// `basic` with something done while the panel is open: `after` with `caption`, cursor at `to`.
fn act(before: Panel, caption: Text, to: Option<(f64, f64)>, after: Panel) -> Scene {
    let mut scene = basic(vec![before]);
    let mut acted = step(1.7, caption, vec![after.clone()]);
    scene.steps[2] = released(&after);
    if let Some(to) = to {
        acted.cursor = to;
        scene.steps[2].cursor = to;
    }
    scene.steps.insert(2, acted);
    scene.still = 2;
    scene
}

/// `value` as stored for `gesture`: "off", or the finger count and "h" or "v".
fn swipe(value: &str) -> Scene {
    let vertical = value.ends_with('v');
    let fingers = match value.as_bytes().first() {
        Some(b'3') => 3,
        Some(b'4') => 4,
        _ => 0,
    };
    let at = |selected| {
        let mut p = panel(tiles(&[DOC, CAL, PHOTO]));
        (p.k, p.at.1, p.selected) = (0.8, 45.0, selected);
        if vertical {
            p.style = Style::Titles;
        }
        p
    };
    let slide = |seconds, caption, panels, from, to| Step {
        pad: Some(Pad {
            // Off still shows a hand swiping, to no effect.
            fingers: if fingers == 0 { 3 } else { fingers },
            vertical,
            from,
            to,
        }),
        ..step(seconds, caption, panels)
    };
    let lifted = |mut done: Step| {
        done.pad = Some(Pad {
            fingers: 0,
            vertical,
            from: 0.0,
            to: 0.0,
        });
        done
    };
    let steps = if fingers == 0 {
        let caption = ("ปัด: ไม่มีอะไรเกิดขึ้น", "Swipe: nothing happens");
        vec![
            lifted(step(0.6, NONE, Vec::new())),
            slide(1.8, caption, Vec::new(), -14.0, 14.0),
        ]
    } else {
        let mut done = released(&at(2));
        done.caption = ("ยกนิ้ว", "Lift");
        vec![
            lifted(step(0.6, NONE, Vec::new())),
            slide(1.2, ("ปัด", "Swipe"), vec![at(1)], -14.0, 0.0),
            slide(1.2, ("ปัดต่อ", "Keep going"), vec![at(2)], 0.0, 14.0),
            lifted(done),
        ]
    };
    Scene {
        desks: vec![desk((0.0, 0.0, WIDTH, HEIGHT))],
        still: steps.len().min(3) - 1,
        steps,
        trail: None,
    }
}

/// What a key of the open switcher does to the selected tile, by its name in `ACTIONS`.
fn session(action: &str) -> Scene {
    if action == "search" {
        return scene("searchKey", "true");
    }
    let before = panel(tiles(&[CAL, DOC, NOTE, PHOTO]));
    let mut after = before.clone();
    let pages = |tile: &Tile| tile.color == DOC.color;
    match action {
        "next" => after.selected = 2,
        "previous" => after.selected = 0,
        "close" => drop(after.tiles.remove(1)),
        "minimize" => after.tiles[1].tag = ("ย่ออยู่", "minimized"),
        "fullscreen" => after.tiles[1].tag = ("เต็มจอ", "full screen"),
        "quit" => after.tiles.retain(|tile| !pages(tile)),
        "hide" => {
            for tile in after.tiles.iter_mut().filter(|tile| pages(tile)) {
                tile.tag = ("ซ่อนอยู่", "hidden");
            }
        }
        _ => {}
    }
    let caption = match ACTIONS.iter().find(|(name, _)| *name == action) {
        Some(&("cancel", _)) => ("กด Esc", "Press Esc"),
        Some(&(_, label)) => label,
        None => NONE,
    };
    let mut scene = act(before, caption, None, after);
    if action == "cancel" {
        // Back to the window in use, the first in the list.
        scene.steps[3].caption = ("ไม่สลับหน้าต่าง", "Nothing switches");
        scene.steps[3].windows = vec![chosen(CAL.color)];
    }
    scene
}

/// The scene for a stored key and value. Keys without a picture of their own show plain switching.
fn scene(key: &str, value: &str) -> Scene {
    let on = value == "true";
    let all = || panel(tiles(&[DOC, CAL, PHOTO]));
    let list = |wins: &[Win]| basic(vec![panel(tiles(wins))]);
    let big = || Panel { k: 1.15, ..all() };
    if let Some(action) = key.strip_prefix("sessionKeys:") {
        return session(action);
    }
    match key {
        "gesture" => swipe(value),
        "menuIcon" => {
            let mut bar = desk((0.0, 0.0, WIDTH, HEIGHT));
            bar.menubar = true;
            bar.icon = Some(MenuIcon::from_name(Some(value)));
            Scene {
                desks: vec![bar],
                steps: vec![step(1.0, NONE, Vec::new())],
                still: 0,
                trail: None,
            }
        }
        "style" => {
            let mut p = all();
            p.style = Style::from_name(Some(value));
            basic(vec![p])
        }
        "size" if value == "auto" => {
            let mut few = all();
            few.k = 1.25;
            let mut many = panel(tiles(&[DOC, CAL, PHOTO, NOTE, MAIL]));
            many.k = 0.8;
            let mut scene = basic(vec![few]);
            scene
                .steps
                .push(step(1.6, ("หน้าต่างเยอะ", "Many windows"), vec![many]));
            // Still: the smaller panel, unlike any fixed size.
            scene.still = scene.steps.len() - 1;
            scene
        }
        "size" => {
            let mut p = all();
            p.k = match value {
                "small" => 0.8,
                "large" => 1.25,
                _ => 1.0,
            };
            basic(vec![p])
        }
        "theme" => {
            let mut p = all();
            match value {
                "light" => p.light = true,
                "dark" => {}
                // Two looks at once: by style, or by the system's appearance.
                _ => {
                    let (mut left, mut right) = (all(), all());
                    (left.k, right.k) = (0.8, 0.8);
                    left.light = true;
                    left.at.0 = 101.0;
                    right.at.0 = 301.0;
                    let labels = if value == "system" {
                        (left.style, right.style) = (Style::Titles, Style::Titles);
                        (("ระบบสว่าง", "Light system"), ("ระบบมืด", "Dark system"))
                    } else {
                        left.style = Style::Thumbnails;
                        right.style = Style::Titles;
                        left.tiles.truncate(2);
                        left.selected = 1;
                        right.k = 1.0;
                        right.tiles.truncate(3);
                        (("Thumbnails", "Thumbnails"), ("Titles", "Titles"))
                    };
                    let mut scene = basic(vec![left, right]);
                    scene.desks = two_desks(labels.0, labels.1);
                    scene.desks[0].light = value == "system";
                    scene.steps[2].windows.clear();
                    return scene;
                }
            }
            basic(vec![p])
        }
        "titleText" | "truncation" => {
            let mut p = all();
            p.style = Style::Titles;
            for (t, (win, long)) in p.tiles.iter_mut().zip([DOC, CAL, PHOTO].iter().zip(LONG)) {
                t.name = match (key, value) {
                    ("truncation", _) => long,
                    (_, "app") => win.app,
                    (_, "both") => win.both,
                    _ => win.title,
                };
            }
            if key == "truncation" {
                p.truncation = Truncation::from_name(Some(value));
                p.k = 0.85;
            }
            basic(vec![p])
        }
        "statusIcons" | "spaceNumbers" | "fullScreenIcon" | "hiddenIcon" | "windowlessIcon" => {
            let mut p = big();
            if on {
                let icons: [&[&str]; 3] = match key {
                    "statusIcons" => [&["1"], &["–", "2"], &["⤢"]],
                    "spaceNumbers" => [&["1"], &["2"], &["3"]],
                    "fullScreenIcon" => [&[], &["⤢"], &[]],
                    "hiddenIcon" => [&[], &["ø"], &[]],
                    _ => [&[], &["?"], &[]],
                };
                for (t, icons) in p.tiles.iter_mut().zip(icons) {
                    t.icons = icons.to_vec();
                }
            }
            basic(vec![p])
        }
        "appBadges" => {
            let mut p = big();
            p.style = Style::AppIcons;
            if on {
                p.tiles[1].count = "3";
                p.tiles[2].count = "12";
            }
            basic(vec![p])
        }
        "tileButtons" => {
            let p = big();
            let to = p.point(1);
            let mut hovered = p.clone();
            hovered.tiles[1].buttons = on;
            act(p, HOVER, Some(to), hovered)
        }
        "apps" => {
            let mut scene = match value {
                "active" => list(&[DOC, NOTE]),
                "others" => list(&[CAL, PHOTO]),
                _ => list(&[DOC, CAL, PHOTO, NOTE]),
            };
            scene.steps[1].caption = ("ใช้ Pages อยู่ แล้วกด ⌘Tab", "In Pages, press ⌘Tab");
            scene
        }
        "onePerApp" => list(&[DOC, CAL, PHOTO, NOTE][..4 - usize::from(on)]),
        "minimized" | "hiddenApps" => {
            let tag = if key == "minimized" {
                ("ย่ออยู่", "minimized")
            } else {
                ("ซ่อนอยู่", "hidden")
            };
            let mut marked = tile(CAL);
            marked.tag = tag;
            let (doc, photo) = (tile(DOC), tile(PHOTO));
            let mut p = panel(match value {
                "normal" => vec![doc, marked, photo],
                "end" => vec![doc, photo, marked],
                _ => vec![doc, photo],
            });
            // Stay on the marked window when it is there.
            p.selected = p.tiles.iter().position(|t| t.tag != NONE).unwrap_or(1);
            basic(vec![p])
        }
        "fullScreen" => {
            let mut p = all();
            p.tiles[1].tag = ("เต็มจอ", "full screen");
            if value == "hide" {
                p.tiles.remove(1);
            }
            basic(vec![p])
        }
        "windowless" => {
            let mut p = all();
            if value == "end" {
                let mut mail = tile(MAIL);
                mail.name = MAIL.app;
                mail.tag = ("ไม่มีหน้าต่าง", "no window");
                p.tiles.push(mail);
                p.selected = 3;
            }
            basic(vec![p])
        }
        "order" => {
            // App name first: that is what the alphabetical order goes by.
            let mut p = match value {
                "newest" => panel(tiles(&[PHOTO, CAL, DOC])),
                "alphabetical" => panel(tiles(&[DOC, PHOTO, CAL])),
                "space" => panel(tiles(&[PHOTO, DOC, CAL])),
                _ => panel(tiles(&[DOC, CAL, PHOTO])),
            };
            p.k = 1.15;
            for (i, t) in p.tiles.iter_mut().enumerate() {
                match value {
                    "newest" => {
                        t.tag = [
                            ("เพิ่งเปิด", "just opened"),
                            ("ก่อนหน้า", "earlier"),
                            ("เก่าสุด", "oldest"),
                        ][i];
                    }
                    "alphabetical" => {
                        let win = [DOC, PHOTO, CAL][i];
                        t.name = win.app;
                    }
                    "space" => t.icons = vec![["1", "2", "3"][i]],
                    _ => {
                        t.tag = [
                            ("ใช้อยู่", "in use"),
                            ("ใช้ก่อนหน้า", "used before"),
                            ("นานแล้ว", "long ago"),
                        ][i];
                    }
                }
            }
            basic(vec![p])
        }
        "spaces" | "screens" => {
            let wins: &[Win] = match value {
                "showing" | "current" => &[DOC, CAL],
                "hidden" => &[PHOTO],
                _ => &[DOC, CAL, PHOTO],
            };
            let mut p = panel(tiles(wins));
            p.style = Style::Titles;
            p.k = 0.9;
            p.at = (if key == "screens" { 100.0 } else { 200.0 }, 98.0);
            let mut scene = basic(vec![p]);
            scene.desks = if key == "spaces" {
                two_desks(
                    ("Space 1 (เห็นอยู่)", "Space 1 (showing)"),
                    ("Space 2", "Space 2"),
                )
            } else {
                two_desks(
                    ("จอ 1 (ตัวสลับ)", "Screen 1 (switcher)"),
                    ("จอ 2", "Screen 2"),
                )
            };
            scene.desks[0].windows = vec![window(10.0, 22.0, BLUE), window(104.0, 22.0, RED)];
            scene.desks[1].windows = vec![window(260.0, 22.0, GREEN)];
            scene.steps[2].windows.clear();
            for s in &mut scene.steps {
                // Clear of the panel, on the first desktop.
                s.cursor = if key == "screens" {
                    (188.0, 62.0)
                } else {
                    (70.0, 96.0)
                };
            }
            scene
        }
        "showOn" => {
            let mine = match value {
                "active" => 1,
                "menubar" => 2,
                _ => 0,
            };
            // The marker named by the value is on the left screen, the other two on the right.
            let side = |marker: usize| usize::from(marker != mine);
            let mut desks = two_desks(NONE, NONE);
            desks[side(2)].menubar = true;
            desks[side(1)].windows.push(Window {
                area: ([60.0, 262.0][side(1)], 14.0, 80.0, 28.0),
                color: BLUE,
                focused: true,
            });
            desks[side(1)].label = ("ใช้อยู่ที่นี่", "Active here");
            let cursor = ([12.0, 222.0][side(0)], 112.0);
            let mut p = panel(tiles(&[DOC, CAL, PHOTO]));
            p.style = Style::Titles;
            p.k = 0.8;
            p.at = (100.0, 97.0);
            let mut scene = basic(vec![p]);
            scene.desks = desks;
            scene.steps[2].windows.clear();
            for s in &mut scene.steps {
                s.cursor = cursor;
            }
            scene
        }
        "delay" => {
            let (wait, clock): (f64, Text) = match value {
                "100" => (0.4, ("รอ 100 ms (เล่นช้าลง)", "waits 100 ms (slowed)")),
                "200" => (0.8, ("รอ 200 ms (เล่นช้าลง)", "waits 200 ms (slowed)")),
                "300" => (1.2, ("รอ 300 ms (เล่นช้าลง)", "waits 300 ms (slowed)")),
                "500" => (2.0, ("รอ 500 ms (เล่นช้าลง)", "waits 500 ms (slowed)")),
                _ => (0.0, ("ขึ้นทันที", "at once")),
            };
            let mut scene = basic(vec![all()]);
            if wait > 0.0 {
                let mut waiting = step(wait, PRESS, Vec::new());
                waiting.clock = clock;
                scene.steps.insert(1, waiting);
                // The still picture is the panel, once the wait is over.
                scene.steps[2].clock = clock;
                scene.still = 2;
            } else {
                scene.steps[1].clock = clock;
            }
            scene
        }
        "fadeOut" => {
            let mut scene = basic(vec![all()]);
            if on {
                let mut ghost = all();
                ghost.ramp = Some(Ramp {
                    from: 1.0,
                    to: 0.0,
                    still: 0.4,
                });
                scene.steps[2].panels = vec![ghost];
            }
            scene.still = 2;
            scene
        }
        "preview" | "previewFade" => {
            let mut p = all();
            p.k = 0.8;
            p.at.1 = 100.0;
            let mut scene = basic(vec![p]);
            if key == "previewFade" || on {
                let ramp = (key == "previewFade" && on).then_some(Ramp {
                    from: 0.0,
                    to: 1.0,
                    still: 0.45,
                });
                let shown = Window {
                    area: (110.0, 8.0, 180.0, 120.0),
                    color: RED,
                    focused: false,
                };
                scene.steps[1].preview = Some((shown.clone(), ramp));
                scene.steps[2].windows = vec![Window {
                    focused: true,
                    ..shown
                }];
            }
            scene
        }
        "movePointer" => {
            let mut p = panel(tiles(&[CAL, PHOTO]));
            p.style = Style::Titles;
            p.k = 0.8;
            p.at = (200.0, 100.0);
            let start = (150.0, 60.0);
            let (near, far) = ((60.0, 40.0), (300.0, 40.0));
            let first = if value == "always" { near } else { start };
            let second = if value == "never" { first } else { far };
            let mut open = p.clone();
            open.selected = 0;
            let open = step(1.1, PRESS, vec![open]);
            let mut done = step(1.4, RELEASE, Vec::new());
            done.windows = vec![Window {
                focused: true,
                ..window(20.0, 22.0, RED)
            }];
            let mut again = step(1.1, PRESS, vec![p]);
            let mut last = step(1.6, RELEASE, Vec::new());
            last.windows = vec![Window {
                focused: true,
                ..window(260.0, 22.0, GREEN)
            }];
            let mut steps = vec![open, done, again.clone(), last.clone()];
            steps[0].cursor = start;
            steps[1].cursor = first;
            (again.cursor, last.cursor) = (first, second);
            (steps[2], steps[3]) = (again, last);
            let mut desks = two_desks(("จอ 1", "Screen 1"), ("จอ 2", "Screen 2"));
            desks[0].windows = vec![window(20.0, 22.0, RED)];
            desks[1].windows = vec![window(260.0, 22.0, GREEN)];
            Scene {
                desks,
                steps,
                still: 3,
                trail: (value != "never").then_some(first),
            }
        }
        "arrows" | "vim" => {
            let mut after = all();
            if on {
                after.selected = 2;
            }
            let caption = if key == "vim" {
                ("กด L", "Press L")
            } else {
                ("กด →", "Press →")
            };
            act(all(), caption, None, after)
        }
        "actionKeys" => {
            let mut after = all();
            if on {
                after.tiles.remove(1);
            }
            act(all(), ("กด W (ปิดหน้าต่าง)", "Press W (close)"), None, after)
        }
        "searchKey" => {
            let mut after = all();
            after.search = on;
            after.at.1 = 74.0;
            let mut scene = act(all(), ("กด S (ค้นหา)", "Press S (search)"), None, after);
            if on {
                scene.steps[3] = step(
                    1.3,
                    ("พิมพ์เพื่อกรองรายการ", "Type to filter"),
                    {
                        let mut found = panel(tiles(&[CAL]));
                        found.search = true;
                        vec![found]
                    },
                );
            }
            scene
        }
        "mouseHover" | "mouseClick" => {
            let p = all();
            let to = p.point(2);
            let mut after = all();
            if on {
                after.selected = 2;
            }
            if key == "mouseHover" {
                act(p, HOVER, Some(to), after)
            } else {
                let mut scene = act(p.clone(), CLICK, Some(to), if on { after } else { p });
                if on {
                    scene.steps[3] = released(&scene.steps[2].panels[0]);
                    scene.steps[3].caption = ("สลับแล้ว", "Switched");
                    scene.steps[3].cursor = to;
                }
                scene
            }
        }
        _ => basic(vec![all()]),
    }
}

/// What the key does, for the label under the scene. Unknown keys get nothing.
fn explanation(key: &str) -> Text {
    match key.split_once(':').map_or(key, |(key, _)| key) {
        "style" => (
            "หน้าต่างเลือกแสดงเป็นภาพหน้าต่าง ไอคอนแอป หรือรายชื่อ",
            "The switcher shows window pictures, app icons or a list of titles.",
        ),
        "size" => (
            "ขนาดของหน้าต่างเลือก อัตโนมัติจะย่อลงเมื่อมีหน้าต่างเยอะ",
            "Switcher size. Automatic shrinks when there are many windows.",
        ),
        "theme" => (
            "สีสว่างหรือมืดของหน้าต่างเลือก",
            "Light or dark colors for the switcher.",
        ),
        "titleText" => (
            "ข้อความที่แสดงกับแต่ละรายการ: ชื่อหน้าต่าง ชื่อแอป หรือทั้งสอง",
            "The text shown with each item: window title, app name or both.",
        ),
        "truncation" => (
            "ชื่อที่ยาวเกินจะถูกตัดด้วย … ตรงตำแหน่งที่เลือก",
            "Where a title that is too long is cut with …",
        ),
        "statusIcons" => (
            "ไอคอนเล็กบอกสถานะ เช่น ย่ออยู่ เต็มจอ หรืออยู่ Space ไหน",
            "Small icons for state: minimized, full screen, which Space.",
        ),
        "spaceNumbers" => (
            "เลขบอกว่าหน้าต่างอยู่ Space ไหน (เมื่อมีหลาย Space)",
            "The number of the window's Space, when there are several.",
        ),
        "fullScreenIcon" => (
            "ไอคอนบอกว่าหน้าต่างนั้นเปิดเต็มจออยู่",
            "An icon marks windows that are in full screen.",
        ),
        "hiddenIcon" => (
            "ไอคอนบอกว่าแอปของหน้าต่างนั้นถูกซ่อนอยู่",
            "An icon marks windows of hidden apps.",
        ),
        "windowlessIcon" => (
            "ไอคอนบอกว่าแอปนั้นไม่มีหน้าต่างเปิดอยู่",
            "An icon marks apps with no open window.",
        ),
        "appBadges" => (
            "ตัวเลขแจ้งเตือนจาก Dock บนไอคอนแอป",
            "The Dock's notification badge on the app icon.",
        ),
        "tileButtons" => (
            "ชี้เมาส์ที่รายการแล้วมีปุ่มปิดแอป ปิด ย่อ และเต็มจอ",
            "Point at an entry for quit, close, minimize and full screen.",
        ),
        "apps" => (
            "เลือกว่าจะแสดงหน้าต่างของแอปไหนบ้าง",
            "Which apps' windows are listed.",
        ),
        "spaces" => (
            "เลือกว่าจะแสดงหน้าต่างจาก Space ไหนบ้าง",
            "Which Spaces' windows are listed.",
        ),
        "screens" => (
            "แสดงหน้าต่างจากทุกจอ หรือเฉพาะจอที่ตัวสลับขึ้น",
            "Windows from all screens, or only the switcher's screen.",
        ),
        "minimized" => (
            "หน้าต่างที่ย่อไว้อยู่ตรงไหนในรายการ หรือไม่แสดง",
            "Where minimized windows go in the list, or not at all.",
        ),
        "hiddenApps" => (
            "หน้าต่างของแอปที่ซ่อนอยู่ตรงไหนในรายการ หรือไม่แสดง",
            "Where windows of hidden apps go in the list, or not at all.",
        ),
        "fullScreen" => (
            "แสดงหรือไม่แสดงหน้าต่างที่เปิดเต็มจอ",
            "Whether full-screen windows are listed.",
        ),
        "windowless" => (
            "แอปที่เปิดอยู่แต่ไม่มีหน้าต่าง จะแสดงต่อท้ายหรือไม่",
            "Whether running apps with no window are listed at the end.",
        ),
        "order" => ("ลำดับของหน้าต่างในรายการ", "The order of windows in the list."),
        "onePerApp" => (
            "แสดงเฉพาะหน้าต่างที่ใช้ล่าสุดของแต่ละแอป",
            "List only the most recently used window of each app.",
        ),
        "showOn" => (
            "หน้าต่างเลือกขึ้นที่จอไหน เมื่อมีหลายจอ",
            "Which screen the switcher opens on, with several screens.",
        ),
        "delay" => (
            "กด ⌘Tab แล้วปล่อยเร็ว จะสลับเลยโดยไม่เห็นหน้าต่างเลือก",
            "Release before the delay to switch without seeing the switcher.",
        ),
        "gesture" => (
            "ปัดบนแทร็กแพดเพื่อเปิดตัวสลับและเลื่อน ยกนิ้วแล้วสลับ",
            "Swipe the trackpad to open and move, lift to switch.",
        ),
        "haptics" => (
            "แทร็กแพดสั่นเบา ๆ เมื่อตัวเลือกเลื่อนจากการปัด",
            "The trackpad taps as a swipe moves the selection.",
        ),
        "fadeOut" => (
            "ปล่อยปุ่มแล้ว หน้าต่างเลือกค่อย ๆ จางหาย",
            "The switcher fades away when you let go.",
        ),
        "preview" => (
            "ภาพหน้าต่างที่เลือกแสดงตรงตำแหน่งจริงของมัน",
            "The selected window is previewed at its own place.",
        ),
        "previewFade" => (
            "ภาพตัวอย่างค่อย ๆ ปรากฏแทนการขึ้นทันที",
            "The preview fades in instead of appearing at once.",
        ),
        "movePointer" => (
            "สลับแล้วย้ายตัวชี้เมาส์ไปกลางหน้าต่างนั้น",
            "After switching, the pointer moves to the window's center.",
        ),
        "arrows" => (
            "ใช้ปุ่มลูกศรเลื่อนตัวเลือกขณะเปิดอยู่",
            "Arrow keys move the selection while the switcher is open.",
        ),
        "vim" => (
            "ใช้ H J K L เลื่อนตัวเลือก (H จะไม่ซ่อนแอป)",
            "H J K L move the selection (H then does not hide).",
        ),
        "actionKeys" => (
            "ปุ่มปิด ย่อ เต็มจอ ออกจากแอป ซ่อน ขณะเปิดตัวสลับ",
            "Keys to close, minimize, full-screen, quit or hide.",
        ),
        "searchKey" => (
            "กด S ขณะเปิดอยู่ เพื่อพิมพ์ค้นหาหน้าต่าง",
            "Press S while open to type and find a window.",
        ),
        "mouseHover" => (
            "เลื่อนเมาส์ไปบนรายการ แล้วรายการนั้นถูกเลือก",
            "Moving the pointer over an entry selects it.",
        ),
        "mouseClick" => (
            "คลิกที่รายการเพื่อสลับไปหน้าต่างนั้น",
            "Click an entry to switch to its window.",
        ),
        "startAtLogin" => (
            "เปิด rustab เองเมื่อ login เข้าเครื่อง",
            "Start rustab when you log in.",
        ),
        "menuIcon" => (
            "ไอคอน rustab บนแถบเมนู ซ่อนแล้วเปิดแอปซ้ำเพื่อดูเมนู",
            "The menu bar icon. If hidden, open the app again for the menu.",
        ),
        "language" => ("ภาษาของข้อความใน rustab", "The language of rustab's text."),
        "backgroundCapture" => (
            "จับภาพหน้าต่างไว้ล่วงหน้าทุก 10 วินาที ใช้พลังงานมากขึ้น",
            "Captures windows every 10 s ahead of time. Uses more power.",
        ),
        "sets" => (
            "ชุดปุ่มลัด แต่ละชุดมีตัวกรองและวิธีสลับของตัวเอง",
            "Shortcut sets, each with its own filters and release action.",
        ),
        "sessionKeys" => (
            "ตั้งปุ่มที่ใช้ขณะเปิดตัวสลับ",
            "The keys used while the switcher is open.",
        ),
        "exceptions" => (
            "แอปหรือหน้าต่างที่ไม่ต้องการให้อยู่ในรายการ",
            "Apps or windows to leave out of the list.",
        ),
        "disabledApps" => (
            "ปิดปุ่มลัดขณะใช้แอปเหล่านี้อยู่ข้างหน้า",
            "Shortcuts are off while these apps are in front.",
        ),
        "export" => ("บันทึกการตั้งค่าทั้งหมดเป็นไฟล์", "Save all settings to a file."),
        "import" => (
            "อ่านการตั้งค่าจากไฟล์ที่ส่งออกไว้",
            "Load settings from an exported file.",
        ),
        "reset" => (
            "คืนการตั้งค่าทั้งหมดเป็นค่าเริ่มต้น",
            "Return every setting to its default.",
        ),
        _ => NONE,
    }
}

fn color((r, g, b): Rgb, alpha: f64) -> CFRetained<CGColor> {
    let part = |v: u8| f64::from(v) / 255.0;
    CGColor::new_srgb(part(r), part(g), part(b), alpha)
}

/// Puts a layer in `parent` at `area`, measured from the top left of the scene.
fn place(parent: &CALayer, layer: &CALayer, (x, y, w, h): Area) {
    layer.setFrame(rect(x, HEIGHT - y - h, w, h));
    layer.setContentsScale(SCALE);
    parent.addSublayer(layer);
}

/// A layer the size of the scene, to fade or toggle as one.
fn group(parent: &CALayer) -> Retained<CALayer> {
    let layer = CALayer::layer();
    place(parent, &layer, (0.0, 0.0, WIDTH, HEIGHT));
    layer
}

fn boxed(parent: &CALayer, area: Area, fill: Rgb, alpha: f64, radius: f64) -> Retained<CALayer> {
    let layer = CALayer::layer();
    layer.setBackgroundColor(Some(&color(fill, alpha)));
    layer.setCornerRadius(radius);
    place(parent, &layer, area);
    layer
}

fn ring(layer: &CALayer, ink: Rgb, width: f64) {
    layer.setBorderColor(Some(&color(ink, 1.0)));
    layer.setBorderWidth(width);
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
}

/// One line of text centered on `y`; the height leaves room for Thai marks.
fn text(
    parent: &CALayer,
    string: &str,
    (x, y, w): (f64, f64, f64),
    size: f64,
    ink: Rgb,
    align: Align,
    truncation: Truncation,
) {
    let layer = CATextLayer::layer();
    let string = NSString::from_str(string);
    // SAFETY: CATextLayer takes an NSString, and the mode constants are immutable.
    unsafe {
        layer.setString(Some(&string));
        layer.setAlignmentMode(match align {
            Align::Left => kCAAlignmentLeft,
            Align::Center => kCAAlignmentCenter,
        });
        layer.setTruncationMode(match truncation {
            Truncation::End => kCATruncationEnd,
            Truncation::Middle => kCATruncationMiddle,
            Truncation::Start => kCATruncationStart,
        });
    }
    layer.setFontSize(size);
    layer.setForegroundColor(Some(&color(ink, 1.0)));
    let height = (size * 1.5).ceil();
    place(parent, &layer, (x, y - height / 2.0, w, height));
}

fn label(parent: &CALayer, string: &str, area: (f64, f64, f64), ink: Rgb) {
    text(
        parent,
        string,
        area,
        10.0,
        ink,
        Align::Center,
        Truncation::End,
    );
}

/// A dark pill with text, its width guessed from the character count.
fn pill(parent: &CALayer, string: &str, right: bool) {
    if string.is_empty() {
        return;
    }
    let marks = |c: &char| matches!(c, '\u{e31}' | '\u{e34}'..='\u{e3a}' | '\u{e47}'..='\u{e4e}');
    let w = string.chars().filter(|c| !marks(c)).count() as f64 * 6.6 + 16.0;
    let x = if right { WIDTH - w - 6.0 } else { 6.0 };
    boxed(parent, (x, 138.0, w, 18.0), BLACK, 0.85, 6.0);
    text(
        parent,
        string,
        (x, 147.0, w),
        11.0,
        WHITE,
        Align::Center,
        Truncation::End,
    );
}

fn draw_window(parent: &CALayer, window: &Window) {
    let (x, y, w, h) = window.area;
    let frame = boxed(parent, window.area, (245, 245, 245), 1.0, 5.0);
    boxed(parent, (x, y, w, 10.0), window.color, 1.0, 4.0);
    boxed(
        parent,
        (x + 6.0, y + h * 0.4, w * 0.6, 4.0),
        (190, 190, 190),
        1.0,
        2.0,
    );
    if window.focused {
        ring(&frame, WHITE, 2.0);
    }
}

/// A menu bar large enough to tell the icons apart.
fn draw_menubar(parent: &CALayer, (x, y, w, _): Area, icon: MenuIcon) {
    boxed(parent, (x, y, w, 28.0), (235, 235, 235), 1.0, 3.0);
    label(parent, "09:41", (x + w - 50.0, y + 14.0, 44.0), BLACK);
    let (left, top) = (x + w - 82.0, y + 5.0);
    let outline = |area| ring(&boxed(parent, area, WHITE, 1.0, 2.0), BLACK, 1.5);
    match icon {
        // The letter of assets/menubar.png.
        MenuIcon::Default => text(
            parent,
            "R",
            (left, y + 14.0, 18.0),
            18.0,
            BLACK,
            Align::Center,
            Truncation::End,
        ),
        MenuIcon::Windows => {
            outline((left, top, 14.0, 12.0));
            outline((left + 5.0, top + 6.0, 14.0, 12.0));
        }
        MenuIcon::Grid => {
            for (dx, dy) in [(0.0, 0.0), (10.0, 0.0), (0.0, 10.0), (10.0, 10.0)] {
                outline((left + dx, top + dy, 8.0, 8.0));
            }
        }
        MenuIcon::Hidden => {}
    }
}

fn draw_panel(parent: &CALayer, panel: &Panel) {
    let (area, places) = panel.layout();
    let (back, ink, edge): (Rgb, Rgb, Rgb) = if panel.light {
        ((214, 214, 214), BLACK, (245, 245, 245))
    } else {
        ((56, 56, 56), WHITE, (120, 120, 120))
    };
    ring(&boxed(parent, area, back, 1.0, 12.0), edge, 1.0);
    let k = panel.k;
    let font = (10.5 * k).max(10.0);
    if panel.search {
        let field = (area.0 + 8.0, area.1 + 6.0, area.2 - 16.0, 18.0);
        ring(&boxed(parent, field, WHITE, 1.0, 5.0), (110, 162, 255), 2.0);
        let found = panel.tiles.len() == 1;
        let typed = if found { tr("ปฏิ|", "cal|") } else { "|" };
        text(
            parent,
            typed,
            (field.0 + 6.0, field.1 + 9.0, field.2 - 12.0),
            11.0,
            BLACK,
            Align::Left,
            Truncation::End,
        );
    }
    for (i, (tile, &(x, y, w, h))) in panel.tiles.iter().zip(&places).enumerate() {
        if i == panel.selected {
            let mark = boxed(parent, (x, y, w, h), (110, 162, 255), 0.3, 7.0);
            ring(&mark, (86, 140, 240), 2.0);
        }
        let name = tr(tile.name.0, tile.name.1);
        let title = |at, align| text(parent, name, at, font, ink, align, panel.truncation);
        // Where the status icons end, and the corner that holds the tag.
        let (icons_right, icons_y, tag_area) = match panel.style {
            Style::Thumbnails => {
                boxed(parent, (x + 5.0, y + 7.0, 8.0, 8.0), tile.color, 1.0, 2.0);
                title((x + 16.0, y + 11.0, w - 20.0), Align::Left);
                let picture = (x + 5.0, y + 21.0, w - 10.0, h - 26.0);
                draw_window(
                    parent,
                    &Window {
                        area: picture,
                        color: tile.color,
                        focused: false,
                    },
                );
                (x + w - 7.0, y + 35.0, (x + 5.0, y + h - 19.0, w - 10.0))
            }
            Style::AppIcons => {
                let side = (34.0 * k).round();
                let icon = (x + (w - side) / 2.0, y + 5.0, side, side);
                boxed(parent, icon, tile.color, 1.0, side / 4.0);
                if !tile.count.is_empty() {
                    let badge = (icon.0 + side - 8.0, y + 1.0, 18.0, 15.0);
                    boxed(parent, badge, (220, 33, 26), 1.0, 7.5);
                    label(parent, tile.count, (badge.0, y + 8.5, 18.0), WHITE);
                }
                title((x + 2.0, y + h - 10.0, w - 4.0), Align::Center);
                (x + w - 3.0, y + 12.0, (x, y + h - 36.0, w))
            }
            Style::Titles => {
                boxed(
                    parent,
                    (x + 6.0, y + h / 2.0 - 5.0, 10.0, 10.0),
                    tile.color,
                    1.0,
                    3.0,
                );
                title((x + 22.0, y + h / 2.0, w - 28.0), Align::Left);
                (x + w - 5.0, y + h / 2.0, (x + w - 70.0, y + 3.0, 66.0))
            }
        };
        for (n, icon) in tile.icons.iter().rev().enumerate() {
            let left = icons_right - 14.0 - n as f64 * 16.0;
            boxed(parent, (left, icons_y - 7.0, 14.0, 14.0), BLACK, 0.85, 7.0);
            label(parent, icon, (left, icons_y, 14.0), WHITE);
        }
        if tile.tag != NONE {
            let (left, top, wide) = tag_area;
            boxed(parent, (left, top, wide, 14.0), BLACK, 0.85, 5.0);
            label(
                parent,
                tr(tile.tag.0, tile.tag.1),
                (left, top + 7.0, wide),
                WHITE,
            );
        }
        if tile.buttons {
            let dots = [
                ((150, 90, 200), "⏻"),
                ((255, 95, 87), "×"),
                ((254, 188, 46), "–"),
                ((40, 200, 64), "⤢"),
            ];
            for (n, (fill, glyph)) in dots.into_iter().enumerate() {
                let left = x + 4.0 + n as f64 * 17.0;
                ring(
                    &boxed(parent, (left, y + 3.0, 15.0, 15.0), fill, 1.0, 7.5),
                    WHITE,
                    1.0,
                );
                label(parent, glyph, (left, y + 10.5, 15.0), BLACK);
            }
        }
    }
}

fn draw_pad(parent: &CALayer, pad: Pad) -> Retained<CALayer> {
    let area = (140.0, 92.0, 120.0, 44.0);
    ring(
        &boxed(parent, area, (225, 225, 228), 1.0, 8.0),
        (120, 120, 120),
        1.0,
    );
    let axis = if pad.vertical { "↕" } else { "↔" };
    label(parent, axis, (area.0 + 2.0, area.1 + 9.0, 14.0), BLACK);
    let hand = group(parent);
    for finger in 0..pad.fingers {
        // Fingers side by side, across the axis of a vertical swipe too.
        let x = 200.0 + (f64::from(finger) - f64::from(pad.fingers - 1) / 2.0) * 18.0;
        let (x, y) = if pad.vertical {
            (x, 114.0 + pad.to * 0.7)
        } else {
            (x + pad.to, 114.0)
        };
        boxed(&hand, (x - 6.0, y - 6.0, 12.0, 12.0), BLUE, 1.0, 6.0);
    }
    hand
}

fn cursor(parent: &CALayer, at: (f64, f64)) -> Retained<CAShapeLayer> {
    let path = CGMutablePath::new();
    let points = [
        (1.0, 17.0),
        (1.0, 2.0),
        (4.5, 5.0),
        (6.5, 0.5),
        (9.5, 2.0),
        (7.5, 6.0),
        (12.0, 6.5),
    ];
    // SAFETY: the path is valid and no transform is passed.
    unsafe {
        CGMutablePath::move_to_point(Some(&path), std::ptr::null(), points[0].0, points[0].1);
        for (x, y) in &points[1..] {
            CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), *x, *y);
        }
    }
    CGMutablePath::close_subpath(Some(&path));
    let layer = CAShapeLayer::layer();
    layer.setPath(Some(&path));
    layer.setFillColor(Some(&color(WHITE, 1.0)));
    layer.setStrokeColor(Some(&color(BLACK, 1.0)));
    layer.setLineWidth(1.0);
    // The tip is the top left corner.
    layer.setAnchorPoint(CGPoint::new(0.0, 1.0));
    layer.setBounds(rect(0.0, 0.0, 13.0, 17.0));
    layer.setPosition(CGPoint::new(at.0, HEIGHT - at.1));
    layer.setContentsScale(SCALE);
    parent.addSublayer(&layer);
    layer
}

/// Loops `layer`'s `key` through `points` (seconds, value) over `total` seconds, linearly.
fn track(layer: &CALayer, key: &str, total: f64, points: &[(f64, f64)]) {
    let animation = CAKeyframeAnimation::animationWithKeyPath(Some(&NSString::from_str(key)));
    let values: Vec<Retained<AnyObject>> = points
        .iter()
        .map(|point| NSNumber::new_f64(point.1).into_super().into_super().into())
        .collect();
    let times: Vec<_> = points
        .iter()
        .map(|point| NSNumber::new_f64(point.0 / total))
        .collect();
    // SAFETY: the values are NSNumbers, the type of the animated properties.
    unsafe { animation.setValues(Some(&NSArray::from_retained_slice(&values))) };
    animation.setKeyTimes(Some(&NSArray::from_retained_slice(&times)));
    animation.setDuration(total);
    animation.setRepeatCount(f32::INFINITY);
    animation.setRemovedOnCompletion(false);
    layer.addAnimation_forKey(&animation, Some(&NSString::from_str(key)));
}

/// Draws `scene` into `root`: looping, or only the step `still`.
fn render(root: &CALayer, scene: &Scene, still: Option<usize>) {
    for desk in &scene.desks {
        let (x, y, w, _) = desk.area;
        let back = if desk.light {
            (150, 186, 204)
        } else {
            (61, 100, 117)
        };
        boxed(root, desk.area, back, 1.0, 9.0);
        if let Some(icon) = desk.icon {
            draw_menubar(root, desk.area, icon);
        } else if desk.menubar {
            boxed(root, (x, y, w, 12.0), (235, 235, 235), 1.0, 3.0);
            label(root, tr("แถบเมนู", "Menu bar"), (x, y + 6.0, w), BLACK);
        }
        for window in &desk.windows {
            draw_window(root, window);
        }
        if desk.label != NONE {
            let ink = if desk.light { BLACK } else { WHITE };
            // Under a focused window, else at the top.
            let below = desk.windows.iter().find(|window| window.focused);
            let at = below.map_or(y + 9.0, |window| window.area.1 + window.area.3 + 9.0);
            label(root, tr(desk.label.0, desk.label.1), (x, at, w), ink);
        }
    }

    let total: f64 = scene.steps.iter().map(|step| step.seconds).sum();
    let mut start = 0.0;
    let mut xs = Vec::new();
    let mut ys = Vec::new();
    let mut last = scene.steps[0].cursor;
    for (index, step) in scene.steps.iter().enumerate() {
        let (from, end) = (start, start + step.seconds);
        start = end;
        let glide = from + GLIDE.min(step.seconds);
        xs.extend([(from, last.0), (glide, step.cursor.0), (end, step.cursor.0)]);
        ys.extend(
            [(from, last.1), (glide, step.cursor.1), (end, step.cursor.1)]
                .map(|(t, y)| (t, HEIGHT - y)),
        );
        last = step.cursor;
        if still.is_some_and(|still| still != index) {
            continue;
        }

        let layer = group(root);
        let ramped = |child: &CALayer, ramp: Ramp| {
            child.setOpacity(ramp.still as f32);
            if still.is_none() {
                let done = from + 0.7_f64.min(step.seconds);
                let points = [
                    (0.0, ramp.from),
                    (from, ramp.from),
                    (done, ramp.to),
                    (total, ramp.to),
                ];
                track(child, "opacity", total, &points);
            }
        };
        for window in &step.windows {
            draw_window(&layer, window);
        }
        if let Some((window, ramp)) = &step.preview {
            let child = group(&layer);
            draw_window(&child, window);
            if let Some(ramp) = *ramp {
                ramped(&child, ramp);
            }
        }
        if let Some(pad) = step.pad {
            let hand = draw_pad(&layer, pad);
            if still.is_none() {
                // The dots are drawn where they end; the layer starts them back along the axis.
                let (key, center, back) = if pad.vertical {
                    ("position.y", HEIGHT / 2.0, (pad.to - pad.from) * 0.7)
                } else {
                    ("position.x", WIDTH / 2.0, pad.from - pad.to)
                };
                let done = from + step.seconds * 0.8;
                let points = [
                    (0.0, center + back),
                    (from, center + back),
                    (done, center),
                    (total, center),
                ];
                track(&hand, key, total, &points);
            }
        }
        for panel in &step.panels {
            let child = group(&layer);
            draw_panel(&child, panel);
            if let Some(ramp) = panel.ramp {
                ramped(&child, ramp);
            }
        }
        pill(&layer, tr(step.caption.0, step.caption.1), false);
        pill(&layer, tr(step.clock.0, step.clock.1), true);
        if still.is_none() {
            layer.setOpacity(0.0);
            let points = [
                (0.0, 0.0),
                (from, 0.0),
                (from, 1.0),
                (end, 1.0),
                (end, 0.0),
                (total, 0.0),
            ];
            track(&layer, "opacity", total, &points);
        }
    }
    let at = scene.steps[still.unwrap_or(0)].cursor;
    if let Some(before) = scene.trail.filter(|_| still.is_some()) {
        cursor(root, before).setOpacity(0.4);
    }
    let pointer = cursor(root, at);
    if still.is_none() {
        track(&pointer, "position.x", total, &xs);
        track(&pointer, "position.y", total, &ys);
    }
}

/// Replaces what `host` shows, without implicit animations.
fn replace(host: &CALayer, scene: Option<(&Scene, Option<usize>)>) {
    CATransaction::begin();
    CATransaction::setDisableActions(true);
    // SAFETY: nil removes every sublayer, and with them their animations.
    unsafe { host.setSublayers(None) };
    if let Some((scene, still)) = scene {
        render(host, scene, still);
    }
    CATransaction::commit();
}

pub(crate) struct Demo {
    /// The 400 x 160 scene. Decoration only: the label says the same in words.
    pub(crate) view: Retained<NSView>,
    /// Up to two lines under it, 400 x 34.
    pub(crate) label: Retained<NSTextField>,
    host: Retained<CALayer>,
    shown: Option<(String, String, bool)>,
}

impl Demo {
    pub(crate) fn new(mtm: MainThreadMarker) -> Demo {
        let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, WIDTH, HEIGHT));
        let host = CALayer::layer();
        host.setMasksToBounds(true);
        host.setCornerRadius(9.0);
        host.setContentsScale(SCALE);
        // Set before wantsLayer, which makes this a layer-hosting view.
        view.setLayer(Some(&host));
        view.setWantsLayer(true);
        view.setAccessibilityElement(false);
        let label = NSTextField::wrappingLabelWithString(&NSString::new(), mtm);
        label.setFrame(rect(0.0, 0.0, WIDTH, 34.0));
        label.setSelectable(false);
        label.setMaximumNumberOfLines(2);
        Demo {
            view,
            label,
            host,
            shown: None,
        }
    }

    /// `key` and `value` as stored. The same pair again keeps the loop running.
    pub(crate) fn show(&mut self, key: &str, value: &str) {
        let still = NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion();
        let wanted = Some((key.to_string(), value.to_string(), still));
        if self.shown == wanted {
            return;
        }
        self.shown = wanted;
        let scene = scene(key, value);
        // A scene with one step has nothing to animate.
        let frozen = (still || scene.steps.len() == 1).then_some(scene.still);
        replace(&self.host, Some((&scene, frozen)));
        let (thai, english) = explanation(key);
        self.label
            .setStringValue(&NSString::from_str(tr(thai, english)));
    }

    /// Removes every layer and animation; `show` starts again.
    pub(crate) fn stop(&mut self) {
        replace(&self.host, None);
        self.shown = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::listing::{
        Apps, FullScreen, Hidden, Minimized, MovePointer, Order, Screens, Spaces, Windowless,
    };
    use crate::panel::{Delay, Gesture, ShowOn, Size, Theme, TitleText};

    const BOOLS: [&str; 17] = [
        "statusIcons",
        "spaceNumbers",
        "fullScreenIcon",
        "hiddenIcon",
        "windowlessIcon",
        "appBadges",
        "tileButtons",
        "onePerApp",
        "fadeOut",
        "preview",
        "previewFade",
        "arrows",
        "vim",
        "actionKeys",
        "searchKey",
        "mouseHover",
        "mouseClick",
    ];

    fn choices() -> Vec<(&'static str, Vec<&'static str>)> {
        macro_rules! names {
            ($($key:literal $kind:ident,)+) => {
                vec![$(($key, $kind::ALL.iter().map(|v| v.name()).collect())),+]
            };
        }
        let mut all: Vec<(&str, Vec<&str>)> = names!(
            "style" Style, "size" Size, "theme" Theme, "titleText" TitleText,
            "truncation" Truncation, "showOn" ShowOn, "delay" Delay, "apps" Apps,
            "spaces" Spaces, "screens" Screens, "minimized" Minimized, "hiddenApps" Hidden,
            "fullScreen" FullScreen, "windowless" Windowless, "order" Order,
            "movePointer" MovePointer, "gesture" Gesture, "menuIcon" MenuIcon,
        );
        all.extend(BOOLS.iter().map(|&key| (key, vec!["true", "false"])));
        all
    }

    #[test]
    fn every_key_is_explained() {
        // Every stored key, and the buttons that store none.
        let buttons = ["startAtLogin", "export", "import", "reset"];
        for key in crate::settings::keys().into_iter().chain(buttons) {
            let (thai, english) = explanation(key);
            assert!(!thai.is_empty() && !english.is_empty(), "{key}");
        }
    }

    #[test]
    fn no_option_leaves_an_empty_desktop() {
        let buttons = ["startAtLogin", "export", "import", "reset"];
        let mut keys: Vec<String> = crate::settings::keys()
            .into_iter()
            .chain(buttons)
            .map(str::to_string)
            .collect();
        keys.extend(ACTIONS.map(|(action, _)| format!("sessionKeys:{action}")));
        let choices = choices();
        for key in &keys {
            assert!(!explanation(key).0.is_empty(), "{key}");
            let values = choices.iter().find(|(other, _)| other == key);
            // `value` in settings.rs says "false" for keys without choices.
            for value in values.map_or_else(|| vec!["false"], |(_, values)| values.clone()) {
                let scene = scene(key, value);
                let panel = scene
                    .steps
                    .iter()
                    .flat_map(|step| &step.panels)
                    .any(|panel| !panel.tiles.is_empty());
                let menubar = scene.desks.iter().any(|desk| desk.menubar);
                let off = (key.as_str(), value) == ("gesture", "off");
                assert!(panel || menubar || off, "{key} = {value}");
            }
        }
    }

    /// The pictures alone, without the words that name the value.
    fn pictures(key: &str, value: &str) -> Scene {
        let mut scene = scene(key, value);
        if key != "delay" {
            for step in &mut scene.steps {
                (step.caption, step.clock) = (NONE, NONE);
            }
        }
        scene
    }

    #[test]
    fn sibling_values_look_different() {
        for (key, values) in choices() {
            for (i, a) in values.iter().enumerate() {
                for b in &values[i + 1..] {
                    assert_ne!(pictures(key, a), pictures(key, b), "{key}: {a} and {b}");
                }
            }
        }
    }

    #[test]
    fn sibling_still_pictures_look_different() {
        let frozen = |key, value| {
            let mut scene = pictures(key, value);
            (
                scene.desks,
                scene.steps.swap_remove(scene.still),
                scene.trail,
            )
        };
        for (key, values) in choices() {
            for (i, a) in values.iter().enumerate() {
                for b in &values[i + 1..] {
                    assert_ne!(frozen(key, a), frozen(key, b), "{key}: {a} and {b}");
                }
            }
        }
    }

    #[test]
    fn loops_and_stops() {
        let root = CALayer::layer();
        replace(&root, Some((&scene("style", "Titles"), None)));
        // SAFETY: the sublayers are not mutated while the array is read.
        let layers = unsafe { root.sublayers() }.unwrap();
        let key = NSString::from_str("opacity");
        // SAFETY: the animation is only checked for presence.
        let animated = |layer: Retained<CALayer>| unsafe { layer.animationForKey(&key) }.is_some();
        assert!(layers.iter().any(animated));
        replace(&root, None);
        // SAFETY: as above.
        assert!(unsafe { root.sublayers() }.is_none_or(|layers| layers.is_empty()));
    }

    /// Still pictures: `RUSTAB_SHOTS=dir cargo test --offline demo -- --ignored`.
    #[test]
    #[ignore]
    fn shots() {
        use objc2::AnyThread;
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
        use objc2_core_graphics::{
            CGBitmapContextCreate, CGBitmapContextCreateImage, CGColorSpace, CGContext,
            CGImageAlphaInfo,
        };
        use objc2_foundation::NSDictionary;

        let dir = std::env::var("RUSTAB_SHOTS").expect("RUSTAB_SHOTS");
        std::fs::create_dir_all(&dir).unwrap();
        // A sheet of cells: each the scene over its two explanation lines.
        let sheet = |name: &str, dark: bool, cells: &[(String, &str, &str, usize)]| {
            let (columns, cell) = (cells.len().min(3), (410.0, 212.0));
            let rows = cells.len().div_ceil(columns);
            let (w, h) = (columns as f64 * cell.0, rows as f64 * cell.1);
            let space = CGColorSpace::new_device_rgb().unwrap();
            // SAFETY: Core Graphics owns the buffer, and the format matches the space.
            let context = unsafe {
                CGBitmapContextCreate(
                    std::ptr::null_mut(),
                    (w * SCALE) as usize,
                    (h * SCALE) as usize,
                    8,
                    0,
                    Some(&space),
                    CGImageAlphaInfo::PremultipliedLast.0,
                )
            }
            .unwrap();
            CGContext::scale_ctm(Some(&context), SCALE, SCALE);
            let (window, ink): (Rgb, Rgb) = if dark {
                ((50, 50, 50), WHITE)
            } else {
                ((236, 236, 236), BLACK)
            };
            CGContext::set_fill_color_with_color(Some(&context), Some(&color(window, 1.0)));
            CGContext::fill_rect(Some(&context), rect(0.0, 0.0, w, h));
            for (i, (title, key, value, at)) in cells.iter().enumerate() {
                let x = (i % columns) as f64 * cell.0 + 5.0;
                let y = h - (i / columns + 1) as f64 * cell.1;
                let stage = CALayer::layer();
                stage.setFrame(rect(0.0, 0.0, WIDTH, HEIGHT));
                let found = scene(key, value);
                let at = if *at == usize::MAX { found.still } else { *at };
                replace(&stage, Some((&found, Some(at))));
                let words = CALayer::layer();
                let (thai, english) = explanation(key);
                text(
                    &words,
                    tr(thai, english),
                    (0.0, 140.0, WIDTH),
                    12.0,
                    ink,
                    Align::Left,
                    Truncation::End,
                );
                text(
                    &words,
                    title,
                    (0.0, 156.0, WIDTH),
                    10.0,
                    ink,
                    Align::Left,
                    Truncation::End,
                );
                for (layer, lift) in [(&stage, 46.0), (&words, 6.0)] {
                    CGContext::save_g_state(Some(&context));
                    CGContext::translate_ctm(Some(&context), x, y + lift);
                    layer.renderInContext(&context);
                    CGContext::restore_g_state(Some(&context));
                }
            }
            let image = CGBitmapContextCreateImage(Some(&context)).unwrap();
            let rep = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &image);
            // SAFETY: PNG takes no properties.
            let png = unsafe {
                rep.representationUsingType_properties(
                    NSBitmapImageFileType::PNG,
                    &NSDictionary::new(),
                )
            }
            .unwrap();
            std::fs::write(format!("{dir}/{name}.png"), png.to_vec()).unwrap();
        };
        let cells = |keys: &[&'static str]| -> Vec<(String, &'static str, &'static str, usize)> {
            choices()
                .into_iter()
                .filter(|(key, _)| keys.contains(key))
                .flat_map(|(key, values)| {
                    values
                        .into_iter()
                        .map(move |value| (format!("{key} = {value}"), key, value, usize::MAX))
                })
                .collect()
        };
        let keys: Vec<&str> = choices().iter().map(|c| c.0).collect();
        for english in [false, true] {
            crate::ENGLISH.store(english, std::sync::atomic::Ordering::Relaxed);
            let lang = if english { "en" } else { "th" };
            for (n, group) in keys.chunks(5).enumerate() {
                sheet(&format!("{lang}-{n}"), false, &cells(group));
            }
        }
        crate::ENGLISH.store(false, std::sync::atomic::Ordering::Relaxed);
        for (name, dark) in [("appearance-light", false), ("appearance-dark", true)] {
            sheet(name, dark, &cells(&["theme"]));
        }
        let moves: Vec<_> = (0..4)
            .map(|step| {
                (
                    format!("movePointer always, step {step}"),
                    "movePointer",
                    "always",
                    step,
                )
            })
            .collect();
        sheet("movePointer-steps", false, &moves);
        sheet("gesture", false, &cells(&["gesture"]));
        let still = |key, value| (format!("{key} = {value}"), key, value, usize::MAX);
        for (action, _) in ACTIONS {
            let key: &str = format!("sessionKeys:{action}").leak();
            sheet(&format!("new-{action}"), false, &[still(key, "false")]);
        }
        for icon in MenuIcon::ALL {
            let name = format!("new-menuIcon-{}", icon.name());
            sheet(&name, false, &[still("menuIcon", icon.name())]);
        }
        sheet("new-plain", false, &[still("language", "system")]);
    }
}
