//! Which entries are listed, in what order, and which one starts selected. Pure functions.

use std::cmp::{Ordering, Reverse};

use crate::panel::choice;
use crate::windows::{self, Info, Needs};

choice!(Apps, All,
    All = "all", "ทุกแอป", "All apps";
    Active = "active", "เฉพาะแอปที่ใช้อยู่", "Active app only";
    Others = "others", "ทุกแอปยกเว้นที่ใช้อยู่", "All but the active app";
);
choice!(Spaces, All,
    All = "all", "ทุก Space", "All Spaces";
    Showing = "showing", "เฉพาะ Space ที่เห็นอยู่", "Visible Spaces only";
    Hidden = "hidden", "เฉพาะ Space ที่ไม่ได้แสดง", "Hidden Spaces only";
);
choice!(Screens, All,
    All = "all", "ทุกจอ", "All screens";
    Current = "current", "เฉพาะจอที่ตัวสลับขึ้น", "Switcher's screen only";
);
choice!(Minimized, End,
    End = "end", "ไว้ท้ายสุด", "At the end";
    Normal = "normal", "เรียงตามปกติ", "In normal order";
    Hide = "hide", "ไม่แสดง", "Hide";
);
choice!(Hidden, Hide,
    Hide = "hide", "ไม่แสดง", "Hide";
    End = "end", "ไว้ท้ายสุด", "At the end";
    Normal = "normal", "เรียงตามปกติ", "In normal order";
);
choice!(FullScreen, Show,
    Show = "show", "แสดง", "Show";
    Hide = "hide", "ไม่แสดง", "Hide";
);
choice!(Windowless, Hide,
    Hide = "hide", "ไม่แสดง", "Hide";
    End = "end", "ไว้ท้ายสุด", "At the end";
);
choice!(MovePointer, Never,
    Never = "never", "ไม่ย้าย", "Don't move";
    Always = "always", "ย้ายทุกครั้ง", "Always";
    OtherScreen = "otherscreen", "เมื่ออยู่คนละจอ", "When on another screen";
);
choice!(Order, Recent,
    Recent = "recent", "ใช้ล่าสุด", "Recently used";
    Newest = "newest", "หน้าต่างใหม่สุด", "Newest window";
    Alphabetical = "alphabetical", "ตัวอักษร", "Alphabetical";
    Space = "space", "ลำดับ Space", "Space order";
);

#[derive(Clone)]
pub(crate) struct Rules {
    pub(crate) apps: Apps,
    pub(crate) spaces: Spaces,
    pub(crate) screens: Screens,
    pub(crate) minimized: Minimized,
    pub(crate) hidden: Hidden,
    pub(crate) full_screen: FullScreen,
    pub(crate) windowless: Windowless,
    pub(crate) order: Order,
    pub(crate) one_per_app: bool,
    /// One rule per line: `bundle.id`, or `bundle.id |` with title text, `!text` or `nowindow`.
    pub(crate) exceptions: String,
}

impl Default for Rules {
    fn default() -> Rules {
        Rules {
            apps: Apps::from_name(None),
            spaces: Spaces::from_name(None),
            screens: Screens::from_name(None),
            minimized: Minimized::from_name(None),
            hidden: Hidden::from_name(None),
            full_screen: FullScreen::from_name(None),
            windowless: Windowless::from_name(None),
            order: Order::from_name(None),
            one_per_app: false,
            exceptions: String::new(),
        }
    }
}

impl Rules {
    pub(crate) fn needs(&self) -> Needs {
        Needs {
            hidden: self.hidden != Hidden::Hide,
            windowless: self.windowless != Windowless::Hide,
            bundle_ids: !parse(&self.exceptions).is_empty(),
            spaces: self.spaces != Spaces::All
                || self.full_screen != FullScreen::Show
                || self.order == Order::Space,
            positions: self.screens != Screens::All,
        }
    }
}

/// Search: every word of `query` is in the app name or the title, in any case.
pub(crate) fn matches(query: &str, app: &str, title: &str) -> bool {
    let text = format!("{app}\n{title}").to_lowercase();
    query
        .to_lowercase()
        .split_whitespace()
        .all(|word| text.contains(word))
}

/// (bundle ID, lowercase title text); no text means the whole app.
fn parse(text: &str) -> Vec<(&str, Option<String>)> {
    text.lines()
        .filter_map(|line| match line.split_once('|') {
            // An unfinished `id |` must not hide the whole app.
            Some((id, part)) => {
                let part = part.trim();
                (!part.is_empty()).then(|| (id.trim(), Some(part.to_lowercase())))
            }
            None => Some((line.trim(), None)),
        })
        .filter(|(id, _)| !id.is_empty())
        .collect()
}

/// Whether the shortcut is off for the front app: a line `bundle.id`, or `bundle.id | fullscreen`
/// while it is full screen.
pub(crate) fn blocked(text: &str, bundle_id: &str, full_screen: impl Fn() -> bool) -> bool {
    parse(text).iter().any(|(id, part)| {
        *id == bundle_id
            && part
                .as_deref()
                .is_none_or(|part| part == "fullscreen" && full_screen())
    })
}

/// The selection once the entries with `keep` false are gone: the same entry, else the next one,
/// else the last.
pub(crate) fn selection_after_removal(keep: &[bool], selected: Option<usize>) -> Option<usize> {
    let left = keep.iter().filter(|&&keep| keep).count();
    let before = keep.iter().take(selected?).filter(|&&keep| keep).count();
    left.checked_sub(1).map(|last| before.min(last))
}

/// `text` with each ID it does not list yet added on its own line.
pub(crate) fn add_apps(text: &str, ids: &[String]) -> String {
    let mut text = text.to_string();
    for id in ids {
        if !text.lines().any(|line| line.trim() == id) {
            if !text.is_empty() && !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(id);
            text.push('\n');
        }
    }
    text
}

/// Whether a center in CoreGraphics coordinates lies on a screen other than `target`. Screens are
/// (x, y, width, height) with a bottom-left origin. A center on no screen counts as unknown.
pub(crate) fn on_other_screen(
    (x, y): (f64, f64),
    primary_height: f64,
    screens: &[(f64, f64, f64, f64)],
    target: (f64, f64, f64, f64),
) -> bool {
    let point = (x, primary_height - y);
    !holds(target, point) && screens.iter().any(|&screen| holds(screen, point))
}

fn holds((left, bottom, width, height): (f64, f64, f64, f64), (x, y): (f64, f64)) -> bool {
    // Bottom-left origin here, so the top edge belongs to the screen: a pointer can rest on it.
    x >= left && x < left + width && y > bottom && y <= bottom + height
}

/// Whether the pointer goes to the chosen window. `center` and `pointer` are CoreGraphics
/// coordinates, `screens` as in `on_other_screen`.
pub(crate) fn moves_pointer(
    to: MovePointer,
    center: (f64, f64),
    pointer: (f64, f64),
    primary_height: f64,
    screens: &[(f64, f64, f64, f64)],
) -> bool {
    match to {
        MovePointer::Never => false,
        MovePointer::Always => true,
        MovePointer::OtherScreen => screens
            .iter()
            .find(|&&screen| holds(screen, (pointer.0, primary_height - pointer.1)))
            .is_some_and(|&screen| on_other_screen(center, primary_height, screens, screen)),
    }
}

/// The entries to show, as indices into `list` in display order, and the selected position.
/// `list` is as `windows::list` returns it; `front` says its first entry is the front window.
pub(crate) fn arrange(
    list: &[&Info],
    rules: &Rules,
    active: Option<i32>,
    front: bool,
    recent: &[u32],
    forward: bool,
) -> (Vec<usize>, Option<usize>) {
    let exceptions = parse(&rules.exceptions);
    let listed = |w: &Info| {
        let wanted_app = match (rules.apps, active) {
            (Apps::Active, Some(pid)) => w.pid == pid,
            (Apps::Others, Some(pid)) => w.pid != pid,
            _ => true,
        };
        let excepted = exceptions.iter().any(|(id, part)| {
            *id == w.bundle_id
                && part.as_deref().is_none_or(|part| {
                    if part == "nowindow" {
                        return w.id == 0;
                    }
                    let (wanted, text) = match part.strip_prefix('!') {
                        Some(text) => (false, text.trim_start()),
                        None => (true, part),
                    };
                    // A bare `!` is unfinished: every title contains nothing.
                    w.id != 0 && w.title.to_lowercase().contains(text) == wanted && !text.is_empty()
                })
        });
        // Minimized, hidden-app and windowless entries follow their own rules, not this one.
        let showing = !(w.away || w.minimized || w.hidden || w.id == 0);
        let filtered = (rules.spaces == Spaces::Showing && w.away)
            || (rules.spaces == Spaces::Hidden && showing)
            || (rules.screens == Screens::Current && w.other_screen)
            || (rules.minimized == Minimized::Hide && w.minimized)
            || (rules.full_screen == FullScreen::Hide && w.full_screen);
        wanted_app && !excepted && !filtered
    };
    // The "at the end" groups.
    let group = |w: &Info| {
        if w.id == 0 {
            3
        } else if w.hidden && rules.hidden == Hidden::End {
            2
        } else if w.minimized && rules.minimized == Minimized::End {
            1
        } else {
            0
        }
    };

    // Recent-use order: on screen front to back, then the rest by recent use.
    let mut shown: Vec<usize> = (0..list.len()).filter(|&i| listed(list[i])).collect();
    shown.sort_by_cached_key(|&i| {
        let w = list[i];
        let away = w.other_space || w.minimized || w.hidden;
        // Minimized windows at the end keep the order they came in.
        let rank = if away && group(w) != 1 {
            recent
                .iter()
                .position(|&id| id == w.id)
                .unwrap_or(usize::MAX)
        } else {
            0
        };
        (group(w), away, rank)
    });
    if rules.one_per_app {
        let mut apps = Vec::new();
        shown.retain(|&i| {
            let new = !apps.contains(&list[i].pid);
            apps.push(list[i].pid);
            new
        });
    }

    let first_is_front = front && shown.first() == Some(&0);
    let picked = windows::initial_selection(shown.len(), forward, first_is_front).map(|i| shown[i]);

    shown.sort_by(|&a, &b| {
        let (a, b) = (list[a], list[b]);
        group(a).cmp(&group(b)).then_with(|| match rules.order {
            Order::Recent => Ordering::Equal,
            Order::Newest => Reverse(a.id).cmp(&Reverse(b.id)),
            Order::Alphabetical => (a.app_name.to_lowercase(), a.title.to_lowercase())
                .cmp(&(b.app_name.to_lowercase(), b.title.to_lowercase())),
            Order::Space => a.space.cmp(&b.space),
        })
    });
    // Shift opens on the last entry shown, whatever the order.
    let selected = if forward {
        picked.and_then(|picked| shown.iter().position(|&i| i == picked))
    } else {
        shown.len().checked_sub(1)
    };
    (shown, selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(id: u32, pid: i32, app: &str, title: &str) -> Info {
        Info {
            id,
            pid,
            app_name: app.into(),
            bundle_id: format!("id.{app}"),
            title: title.into(),
            ..Info::default()
        }
    }

    /// As `windows::list` orders it: on screen, other Space, hidden, minimized, windowless.
    fn mixed() -> Vec<Info> {
        vec![
            window(10, 1, "Beta", "one"),
            window(30, 2, "alpha", "two"),
            window(20, 1, "Beta", "Three"),
            Info {
                other_space: true,
                away: true,
                full_screen: true,
                space: 1,
                ..window(40, 3, "Gamma", "far")
            },
            Info {
                other_space: true,
                away: true,
                space: 2,
                ..window(50, 2, "alpha", "farther")
            },
            Info {
                hidden: true,
                ..window(60, 4, "Delta", "hid")
            },
            Info {
                minimized: true,
                ..window(70, 2, "alpha", "min")
            },
            window(0, 5, "Empty", ""),
        ]
    }

    fn run(list: &[Info], rules: &Rules, forward: bool) -> (Vec<u32>, Option<u32>) {
        let refs: Vec<&Info> = list.iter().collect();
        let (shown, selected) = arrange(&refs, rules, Some(1), true, &[10, 50, 40], forward);
        let ids: Vec<u32> = shown.iter().map(|&i| list[i].id).collect();
        let selected = selected.map(|at| ids[at]);
        (ids, selected)
    }

    fn ids(rules: Rules) -> Vec<u32> {
        run(&mixed(), &rules, true).0
    }

    #[test]
    fn search_matches_every_word() {
        let (app, title) = ("Google Chrome", "รายงานประจำปี 2026 - Docs");
        for query in [
            "",
            "  ",
            "chrome",
            "CHROME docs",
            "docs google",
            "รายงาน",
            "ปี chr",
            "ประจำ 2026",
        ] {
            assert!(matches(query, app, title), "{query}");
        }
        for query in ["safari", "chrome safari", "รายจ่าย", "chromeรายงาน"]
        {
            assert!(!matches(query, app, title), "{query}");
        }
    }

    #[test]
    fn defaults_are_the_old_order() {
        // At defaults no hidden or windowless entries are collected.
        let list: Vec<Info> = mixed()
            .into_iter()
            .filter(|w| !w.hidden && w.id != 0)
            .collect();
        let (shown, selected) = run(&list, &Rules::default(), true);
        assert_eq!(shown, [10, 30, 20, 50, 40, 70]);
        assert_eq!(selected, Some(30));
        assert_eq!(run(&list, &Rules::default(), false).1, Some(70));
        let needs = Rules::default().needs();
        assert!(!(needs.hidden || needs.windowless || needs.bundle_ids));
        assert!(!(needs.spaces || needs.positions));
    }

    #[test]
    fn each_filter() {
        let rules = Rules::default;
        assert_eq!(
            ids(Rules {
                apps: Apps::Active,
                ..rules()
            }),
            [10, 20]
        );
        assert_eq!(
            ids(Rules {
                apps: Apps::Others,
                ..rules()
            }),
            [30, 50, 40, 60, 70, 0]
        );
        assert_eq!(
            ids(Rules {
                spaces: Spaces::Showing,
                ..rules()
            }),
            [10, 30, 20, 60, 70, 0]
        );
        assert_eq!(
            ids(Rules {
                full_screen: FullScreen::Hide,
                ..rules()
            }),
            [10, 30, 20, 50, 60, 70, 0]
        );
        assert_eq!(
            ids(Rules {
                minimized: Minimized::Hide,
                ..rules()
            }),
            [10, 30, 20, 50, 40, 60, 0]
        );
        let mut list = mixed();
        list[1].other_screen = true;
        assert!(run(&list, &rules(), true).0.contains(&30));
        let current = Rules {
            screens: Screens::Current,
            ..rules()
        };
        assert!(!run(&list, &current, true).0.contains(&30));
    }

    #[test]
    fn end_groups_stay_last_in_every_order() {
        for &order in Order::ALL {
            let rules = Rules {
                order,
                hidden: Hidden::End,
                ..Rules::default()
            };
            let shown = ids(rules);
            assert_eq!(shown[shown.len() - 3..], [70, 60, 0], "{order:?}");
        }
        // Normal order puts them among the others.
        let normal = Rules {
            minimized: Minimized::Normal,
            hidden: Hidden::Normal,
            ..Rules::default()
        };
        assert_eq!(ids(normal), [10, 30, 20, 50, 40, 60, 70, 0]);
    }

    #[test]
    fn each_order_keeps_the_previous_window_selected() {
        let order = |order| {
            let mut list = mixed();
            for (w, space) in list.iter_mut().zip([0, 0, 0, 1, 2, 0, 0, 0]) {
                w.space = space;
            }
            let rules = Rules {
                order,
                ..Rules::default()
            };
            let (shown, selected) = run(&list, &rules, true);
            assert_eq!(selected, Some(30), "{order:?}");
            assert_eq!(run(&list, &rules, false).1, Some(0), "Shift, {order:?}");
            shown
        };
        assert_eq!(order(Order::Recent), [10, 30, 20, 50, 40, 60, 70, 0]);
        assert_eq!(order(Order::Newest), [60, 50, 40, 30, 20, 10, 70, 0]);
        assert_eq!(order(Order::Alphabetical), [50, 30, 10, 20, 60, 40, 70, 0]);
        assert_eq!(order(Order::Space), [10, 30, 20, 60, 40, 50, 70, 0]);
    }

    #[test]
    fn one_per_app_keeps_the_most_recent() {
        let rules = Rules {
            one_per_app: true,
            ..Rules::default()
        };
        assert_eq!(
            run(&mixed(), &rules, true),
            (vec![10, 30, 40, 60, 0], Some(30))
        );
    }

    #[test]
    fn filtered_apps_are_not_windowless() {
        // `windows::list` adds ID 0 only for an app with no window anywhere; filtering adds none.
        let list = [window(10, 1, "Beta", "one"), window(30, 2, "alpha", "two")];
        let rules = Rules {
            windowless: Windowless::End,
            exceptions: "id.alpha | two".into(),
            ..Rules::default()
        };
        assert_eq!(run(&list, &rules, true).0, [10]);
        // Several entries without an ID are all kept.
        let list = [window(0, 5, "Empty", ""), window(0, 6, "Other", "")];
        assert_eq!(run(&list, &Rules::default(), true).0.len(), 2);
    }

    #[test]
    fn exceptions_parse_and_match() {
        assert_eq!(
            parse("\n  a.b  \n\nc.d |  รายงาน ลับ \ne.f | x | Y\n g.h |  \n | z\n"),
            [
                ("a.b", None),
                ("c.d", Some("รายงาน ลับ".into())),
                ("e.f", Some("x | y".into())),
            ]
        );
        let list = [
            window(1, 1, "a", "รายงาน ลับ 2027"),
            window(2, 2, "b", "X | y tail"),
            window(3, 3, "c", "keep"),
            window(0, 1, "a", ""),
        ];
        let rules = |text: &str| Rules {
            exceptions: text.into(),
            ..Rules::default()
        };
        let shown = |text: &str| run(&list, &rules(text), true).0;
        assert_eq!(shown("id.a | รายงาน\nid.b | x | Y"), [3, 0]);
        assert_eq!(shown("id.a"), [2, 3]);
        assert_eq!(shown("ID.A\nid"), [1, 2, 3, 0]);
        assert!(rules("id.a").needs().bundle_ids);
        assert!(!rules(" \n").needs().bundle_ids);
    }

    #[test]
    fn front_filtered_out_selects_the_first() {
        let rules = Rules {
            exceptions: "id.Beta | one".into(),
            ..Rules::default()
        };
        assert_eq!(run(&mixed(), &rules, true).1, Some(30));
        let rules = Rules {
            apps: Apps::Others,
            order: Order::Newest,
            ..Rules::default()
        };
        assert_eq!(run(&mixed(), &rules, true).1, Some(30));
    }

    #[test]
    fn empty_and_one_entry() {
        assert_eq!(run(&[], &Rules::default(), true), (vec![], None));
        assert_eq!(run(&[], &Rules::default(), false), (vec![], None));
        let one = [window(10, 1, "a", "t")];
        for forward in [true, false] {
            assert_eq!(run(&one, &Rules::default(), forward), (vec![10], Some(10)));
        }
    }

    #[test]
    fn screen_of_a_center() {
        // A second screen above the 1000 x 800 primary one.
        let screens = [(0.0, 0.0, 1000.0, 800.0), (0.0, 800.0, 1000.0, 600.0)];
        let other = |center| on_other_screen(center, 800.0, &screens, screens[0]);
        assert!(!other((10.0, 10.0)));
        assert!(other((10.0, -10.0)));
        assert!(!other((5000.0, 10.0)));
    }

    #[test]
    fn negated_and_windowless_exceptions() {
        let list = [
            window(1, 1, "a", "Work notes"),
            window(2, 1, "a", "other"),
            window(3, 1, "a", ""),
            window(4, 1, "a", "has NoWindow in it"),
            window(0, 1, "a", ""),
        ];
        let shown = |text: &str| {
            let rules = Rules {
                exceptions: text.into(),
                ..Rules::default()
            };
            run(&list, &rules, true).0
        };
        assert_eq!(shown("id.a | !work"), [1, 0]);
        assert_eq!(shown("id.a | ! WORK "), [1, 0]);
        assert_eq!(shown("id.a | !"), [1, 2, 3, 4, 0]);
        assert_eq!(shown("id.a | NoWindow"), [1, 2, 3, 4]);
        assert_eq!(shown("id.a | owindow"), [1, 2, 3, 0]);
    }

    #[test]
    fn hidden_spaces_only() {
        let rules = Rules {
            spaces: Spaces::Hidden,
            ..Rules::default()
        };
        assert!(rules.needs().spaces);
        assert_eq!(ids(rules), [50, 40, 60, 70, 0]);
    }

    #[test]
    fn where_the_pointer_goes() {
        // A second screen above the 1000 x 800 primary one.
        let screens = [(0.0, 0.0, 1000.0, 800.0), (0.0, 800.0, 1000.0, 600.0)];
        let moves = |to, center| moves_pointer(to, center, (10.0, 10.0), 800.0, &screens);
        assert!(!moves(MovePointer::Never, (10.0, -10.0)));
        assert!(moves(MovePointer::Always, (10.0, 10.0)));
        assert!(!moves(MovePointer::OtherScreen, (500.0, 500.0)));
        assert!(moves(MovePointer::OtherScreen, (10.0, -10.0)));
        assert!(!moves(MovePointer::OtherScreen, (5000.0, 10.0)));
        let top = |center| {
            let to = MovePointer::OtherScreen;
            moves_pointer(to, center, (10.0, 0.0), 800.0, &screens)
        };
        assert!(!top((500.0, 500.0)));
        assert!(top((10.0, -10.0)));
        assert_eq!(MovePointer::from_name(None), MovePointer::Never);
    }

    #[test]
    fn disabled_apps() {
        let text = "a.b\n c.d | FullScreen \ne.f | other\ng.h |";
        for (id, full_screen, expected) in [
            ("a.b", false, true),
            ("c.d", false, false),
            ("c.d", true, true),
            ("e.f", true, false),
            ("g.h", true, false),
            ("x.y", true, false),
        ] {
            assert_eq!(blocked(text, id, || full_screen), expected, "{id}");
        }
    }

    #[test]
    fn selection_survives_removal() {
        let (t, f) = (true, false);
        for (keep, selected, expected) in [
            (&[t, f, t][..], Some(1), Some(1)),
            (&[f, t, t], Some(2), Some(1)),
            (&[t, t, f], Some(2), Some(1)),
            (&[t, f, f], Some(0), Some(0)),
            (&[f], Some(0), None),
            (&[t], None, None),
        ] {
            assert_eq!(
                selection_after_removal(keep, selected),
                expected,
                "{keep:?}"
            );
        }
    }

    #[test]
    fn adding_apps_skips_duplicates() {
        let ids = ["a.b".to_string(), "c.d".to_string(), "c.d".to_string()];
        assert_eq!(add_apps("a.b\nx | y", &ids), "a.b\nx | y\nc.d\n");
        assert_eq!(add_apps("", &ids[..1]), "a.b\n");
    }
}
