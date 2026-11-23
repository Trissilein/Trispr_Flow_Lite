//! Where the overlay window goes. Pure math on physical pixels; the caller
//! turns Tauri monitors into `Mon`.
//!
//! One anchor, stored as percent of a monitor's work area (taskbar excluded),
//! so the overlay sits at the same spot on every monitor whatever its size or
//! scale. The anchor is a point inside the window (`origin`, logical px): the
//! centre of the meter, or of the card. The window follows
//! the mouse cursor to the monitor it is on.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn right(&self) -> i32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> i32 {
        self.y + self.h
    }
    fn contains(&self, px: f64, py: f64) -> bool {
        px >= f64::from(self.x)
            && px < f64::from(self.right())
            && py >= f64::from(self.y)
            && py < f64::from(self.bottom())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mon {
    pub name: String,
    pub bounds: Rect,
    /// Without the taskbar.
    pub work: Rect,
    pub scale: f64,
    pub primary: bool,
}

/// Percent (0 to 100) of a monitor's work area, left to right and top to bottom.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Anchor {
    pub x: f64,
    pub y: f64,
}

/// Bottom centre, 90 % down: the old app's default (overlay_pos 50 / 90).
pub const DEFAULT_ANCHOR: Anchor = Anchor { x: 50.0, y: 90.0 };

impl Anchor {
    /// Inside 0..=100 and rounded to two decimals, so the settings file stays readable.
    fn tidy(self) -> Self {
        let t = |v: f64| {
            if v.is_finite() {
                (v.clamp(0.0, 100.0) * 100.0).round() / 100.0
            } else {
                50.0
            }
        };
        Self {
            x: t(self.x),
            y: t(self.y),
        }
    }
}

/// The position of 0.2.0 and earlier: monitor name plus the window's top-left
/// offset from the monitor origin. Read only, to migrate it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub monitor: String,
    pub x: i32,
    pub y: i32,
}

/// Keep a `w` x `h` window inside `area`. A window larger than the area sticks to its top-left.
pub fn clamp_into(x: i32, y: i32, w: i32, h: i32, area: Rect) -> (i32, i32) {
    (
        x.clamp(area.x, (area.right() - w).max(area.x)),
        y.clamp(area.y, (area.bottom() - h).max(area.y)),
    )
}

/// Usable area of a monitor; the full bounds when the work area is empty.
pub fn area(m: &Mon) -> Rect {
    if m.work.w > 0 && m.work.h > 0 {
        m.work
    } else {
        m.bounds
    }
}

fn phys(logical: (f64, f64), scale: f64) -> (i32, i32) {
    (
        ((logical.0 * scale).round() as i32).max(1),
        ((logical.1 * scale).round() as i32).max(1),
    )
}

/// The monitor that holds the physical point (the mouse cursor).
pub fn monitor_at(point: (f64, f64), mons: &[Mon]) -> Option<&Mon> {
    mons.iter().find(|m| m.bounds.contains(point.0, point.1))
}

/// What the follow check found.
#[derive(Debug, PartialEq, Eq)]
pub enum Follow {
    /// The cursor is on the monitor the overlay is on.
    Stay,
    /// Another monitor: place the overlay there.
    Move,
    /// On no known monitor: the list is stale, read it again.
    Refresh,
}

pub fn follow(cursor: (f64, f64), current: Option<&str>, mons: &[Mon]) -> Follow {
    match monitor_at(cursor, mons) {
        None => Follow::Refresh,
        Some(m) if Some(m.name.as_str()) == current => Follow::Stay,
        Some(_) => Follow::Move,
    }
}

/// Where the window goes, in physical pixels.
#[derive(Debug, PartialEq, Eq)]
pub struct Target {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub monitor: String,
}

/// Monitor for the window: under the cursor, else the one it is on, else the primary, else the first.
fn pick<'a>(cursor: Option<(f64, f64)>, current: Option<&str>, mons: &'a [Mon]) -> Option<&'a Mon> {
    cursor
        .and_then(|c| monitor_at(c, mons))
        .or_else(|| mons.iter().find(|m| Some(m.name.as_str()) == current))
        .or_else(|| mons.iter().find(|m| m.primary))
        .or_else(|| mons.first())
}

/// Position and physical size of a window of `size` logical px whose point
/// `origin` sits on the anchor, on the monitor `pick` chooses. `None` without a monitor.
pub fn target(
    anchor: Option<Anchor>,
    origin: (f64, f64),
    size: (f64, f64),
    cursor: Option<(f64, f64)>,
    current: Option<&str>,
    mons: &[Mon],
) -> Option<Target> {
    let m = pick(cursor, current, mons)?;
    let a = area(m);
    let p = anchor.unwrap_or(DEFAULT_ANCHOR).tidy();
    let (w, h) = phys(size, m.scale);
    let ax = a.x + (f64::from(a.w) * p.x / 100.0).round() as i32;
    let ay = a.y + (f64::from(a.h) * p.y / 100.0).round() as i32;
    let (ox, oy) = (
        (origin.0 * m.scale).round() as i32,
        (origin.1 * m.scale).round() as i32,
    );
    let (x, y) = clamp_into(ax - ox, ay - oy, w, h, a);
    Some(Target {
        x,
        y,
        w,
        h,
        monitor: m.name.clone(),
    })
}

/// The anchor for a window the user dropped at `(x, y)` (physical top-left).
/// The monitor is the one that holds the window's anchor point; `None` when it is on none.
pub fn to_anchor(x: i32, y: i32, origin: (f64, f64), mons: &[Mon]) -> Option<Anchor> {
    let (m, px, py) = holder(x, y, origin, mons)?;
    let a = area(m);
    Some(
        Anchor {
            x: f64::from(px - a.x) / f64::from(a.w.max(1)) * 100.0,
            y: f64::from(py - a.y) / f64::from(a.h.max(1)) * 100.0,
        }
        .tidy(),
    )
}

/// The monitor that holds the `origin` of a window at `(x, y)` (physical top-left), and where that point is.
pub fn holder(x: i32, y: i32, origin: (f64, f64), mons: &[Mon]) -> Option<(&Mon, i32, i32)> {
    mons.iter().find_map(|m| {
        let px = x + (origin.0 * m.scale).round() as i32;
        let py = y + (origin.1 * m.scale).round() as i32;
        m.bounds
            .contains(f64::from(px), f64::from(py))
            .then_some((m, px, py))
    })
}

/// Within `zone` percent of the horizontal centre: exactly the centre, and `true`.
pub fn snap_centre(a: Anchor, zone: f64) -> (Anchor, bool) {
    if (a.x - 50.0).abs() <= zone {
        (Anchor { x: 50.0, y: a.y }, true)
    } else {
        (a, false)
    }
}

/// While dragged: the left edge that puts a window at `(x, y)` (physical) with its `origin` on the
/// centre line of its monitor's work area, when it is within `zone` percent of it. The move grid
/// covers the work area and draws its pink line at the same column (overlay.css).
pub fn snap_x(x: i32, y: i32, origin: (f64, f64), mons: &[Mon], zone: f64) -> Option<i32> {
    let (m, px, _) = holder(x, y, origin, mons)?;
    let a = area(m);
    let mid = a.x + a.w / 2;
    (f64::from((px - mid).abs()) <= f64::from(a.w) * zone / 100.0).then_some(x + mid - px)
}

/// A 0.2.0 position as an anchor. `origin` is where the anchor sits in the
/// window (the status dot of the card). `None` when its monitor is gone.
pub fn migrate(old: &Saved, origin: (f64, f64), mons: &[Mon]) -> Option<Anchor> {
    let m = mons.iter().find(|m| m.name == old.monitor)?;
    let a = area(m);
    let px = m.bounds.x + old.x + (origin.0 * m.scale).round() as i32;
    let py = m.bounds.y + old.y + (origin.1 * m.scale).round() as i32;
    Some(
        Anchor {
            x: f64::from(px - a.x) / f64::from(a.w.max(1)) * 100.0,
            y: f64::from(py - a.y) / f64::from(a.h.max(1)) * 100.0,
        }
        .tidy(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Meter of 72 x 72 logical px, anchored at its centre.
    const SIZE: (f64, f64) = (72.0, 72.0);
    const ORIGIN: (f64, f64) = (36.0, 36.0);

    fn mon(name: &str, x: i32, y: i32, w: i32, h: i32, scale: f64, primary: bool) -> Mon {
        Mon {
            name: name.into(),
            bounds: Rect { x, y, w, h },
            // 48 px taskbar at the bottom
            work: Rect { x, y, w, h: h - 48 },
            scale,
            primary,
        }
    }

    /// The home PC: DISPLAY1 primary at the origin, DISPLAY2 to the right.
    fn home() -> Vec<Mon> {
        vec![
            mon("D1", 0, 0, 3440, 1440, 1.0, true),
            mon("D2", 3440, 0, 2560, 1440, 1.0, false),
        ]
    }

    fn at(a: Anchor, cursor: (f64, f64), mons: &[Mon]) -> Target {
        target(Some(a), ORIGIN, SIZE, Some(cursor), None, mons).unwrap()
    }

    /// Where the anchor point lands on screen.
    fn point(t: &Target, scale: f64) -> (i32, i32) {
        (
            t.x + (ORIGIN.0 * scale).round() as i32,
            t.y + (ORIGIN.1 * scale).round() as i32,
        )
    }

    const MID: Anchor = Anchor { x: 25.0, y: 50.0 };

    #[test]
    fn percent_becomes_pixels_of_the_work_area() {
        let mons = home();
        // D1: work area 3440 x 1392; 25 % = 860, 50 % = 696
        let t = at(MID, (100.0, 100.0), &mons);
        assert_eq!(t.monitor, "D1");
        assert_eq!(point(&t, 1.0), (860, 696));
        // D2: work area 2560 x 1392 at x 3440
        let t = at(MID, (4000.0, 100.0), &mons);
        assert_eq!(t.monitor, "D2");
        assert_eq!(point(&t, 1.0), (3440 + 640, 696));
        assert_eq!((t.w, t.h), (72, 72));
    }

    #[test]
    fn same_anchor_is_the_same_share_on_every_monitor() {
        let mons = home();
        for (cursor, m) in [((10.0, 10.0), &mons[0]), ((3500.0, 10.0), &mons[1])] {
            let t = at(MID, cursor, &mons);
            let (px, py) = point(&t, 1.0);
            let share_x = f64::from(px - m.work.x) / f64::from(m.work.w);
            let share_y = f64::from(py - m.work.y) / f64::from(m.work.h);
            assert!((share_x - 0.25).abs() < 0.001, "{share_x}");
            assert!((share_y - 0.5).abs() < 0.001, "{share_y}");
        }
    }

    #[test]
    fn dpi_scales_size_and_origin_not_the_anchor() {
        let mons = vec![
            mon("A", 0, 0, 1920, 1080, 1.0, true),
            mon("B", 1920, 0, 2880, 1620, 1.5, false),
        ];
        let b = at(MID, (2000.0, 10.0), &mons);
        assert_eq!(b.monitor, "B");
        // physical size 108 x 108, origin 54; work area 2880 x 1572
        assert_eq!((b.w, b.h), (108, 108));
        assert_eq!(point(&b, 1.5), (1920 + 720, 786));
        let a = at(MID, (10.0, 10.0), &mons);
        assert_eq!((a.w, a.h), (72, 72));
        assert_eq!(point(&a, 1.0), (480, 516));
    }

    #[test]
    fn the_window_stays_inside_the_work_area() {
        let mons = home();
        let corner = Anchor { x: 100.0, y: 100.0 };
        let t = at(corner, (10.0, 10.0), &mons);
        assert_eq!((t.x + t.w, t.y + t.h), (3440, 1392), "above the taskbar");
        let origin = Anchor { x: 0.0, y: 0.0 };
        let t = at(origin, (4000.0, 10.0), &mons);
        assert_eq!((t.x, t.y), (3440, 0));
    }

    #[test]
    fn no_anchor_is_bottom_centre_of_the_cursor_monitor() {
        let mons = home();
        let t = target(None, ORIGIN, SIZE, Some((4000.0, 5.0)), None, &mons).unwrap();
        assert_eq!(t.monitor, "D2");
        assert_eq!(point(&t, 1.0).0, 3440 + 1280);
        // 90 % of 1392 (the old app's default)
        assert_eq!(point(&t, 1.0).1, 1253);
    }

    #[test]
    fn monitor_choice_falls_back_cursor_then_current_then_primary() {
        let mons = home();
        let go =
            |cursor, cur| target(Some(MID), ORIGIN, SIZE, cursor, cur, &mons).map(|t| t.monitor);
        assert_eq!(go(Some((4000.0, 5.0)), Some("D1")).as_deref(), Some("D2"));
        // cursor on no monitor (just left the screens): stay where it is
        assert_eq!(go(Some((-50.0, 5.0)), Some("D2")).as_deref(), Some("D2"));
        assert_eq!(go(None, Some("D2")).as_deref(), Some("D2"));
        // that monitor is gone: the primary
        assert_eq!(go(None, Some("GONE")).as_deref(), Some("D1"));
        assert_eq!(go(None, None).as_deref(), Some("D1"));
        assert_eq!(
            target(Some(MID), ORIGIN, SIZE, None, None, &[]),
            None,
            "no monitor, no position"
        );
    }

    #[test]
    fn first_monitor_is_primary_when_none_is_marked() {
        let mons = vec![
            mon("A", 0, 0, 1000, 800, 1.0, false),
            mon("B", 1000, 0, 1000, 800, 1.0, false),
        ];
        let t = target(None, ORIGIN, SIZE, None, None, &mons).unwrap();
        assert_eq!(t.monitor, "A");
    }

    #[test]
    fn work_area_missing_uses_the_bounds() {
        let mut m = mon("D1", 0, 0, 1000, 800, 1.0, true);
        m.work = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        let t = at(Anchor { x: 50.0, y: 50.0 }, (5.0, 5.0), &[m]);
        assert_eq!(point(&t, 1.0), (500, 400));
    }

    #[test]
    fn monitor_left_of_the_primary_has_negative_coordinates() {
        let mons = vec![
            mon("D1", 0, 0, 1920, 1080, 1.0, true),
            mon("D0", -1920, 0, 1920, 1080, 1.0, false),
        ];
        let t = at(Anchor { x: 50.0, y: 50.0 }, (-100.0, 10.0), &mons);
        assert_eq!(t.monitor, "D0");
        assert_eq!(point(&t, 1.0), (-960, 516));
    }

    #[test]
    fn a_dropped_window_becomes_an_anchor_and_back() {
        for mons in [
            home(),
            vec![
                mon("A", 0, 0, 1920, 1080, 1.0, true),
                mon("B", 1920, 0, 2880, 1620, 1.5, false),
            ],
        ] {
            for cursor in [(10.0, 10.0), (mons[1].bounds.x as f64 + 10.0, 10.0)] {
                let m = monitor_at(cursor, &mons).unwrap();
                // dropped with its anchor point at (40 %, 30 %) of this monitor's work area
                let (px, py) = (
                    m.work.x + (f64::from(m.work.w) * 0.4) as i32,
                    m.work.y + (f64::from(m.work.h) * 0.3) as i32,
                );
                let (x, y) = (
                    px - (ORIGIN.0 * m.scale).round() as i32,
                    py - (ORIGIN.1 * m.scale).round() as i32,
                );
                let a = to_anchor(x, y, ORIGIN, &mons).unwrap();
                assert!(
                    (a.x - 40.0).abs() < 0.1 && (a.y - 30.0).abs() < 0.1,
                    "{a:?}"
                );
                let t = at(a, cursor, &mons);
                assert!(
                    (t.x - x).abs() <= 1 && (t.y - y).abs() <= 1,
                    "{t:?} vs {x},{y}"
                );
            }
        }
        assert_eq!(to_anchor(-5000, 0, ORIGIN, &home()), None, "on no monitor");
    }

    #[test]
    fn anchor_is_tidied() {
        let a = Anchor {
            x: 33.33333,
            y: 140.0,
        }
        .tidy();
        assert_eq!((a.x, a.y), (33.33, 100.0));
        assert_eq!(
            Anchor {
                x: f64::NAN,
                y: -4.0
            }
            .tidy(),
            Anchor { x: 50.0, y: 0.0 }
        );
    }

    #[test]
    fn follow_sees_the_cursor_cross_monitors() {
        let mons = home();
        assert_eq!(follow((10.0, 10.0), Some("D1"), &mons), Follow::Stay);
        assert_eq!(follow((3439.0, 10.0), Some("D1"), &mons), Follow::Stay);
        assert_eq!(follow((3440.0, 10.0), Some("D1"), &mons), Follow::Move);
        assert_eq!(follow((10.0, 10.0), None, &mons), Follow::Move);
        assert_eq!(follow((-1.0, 10.0), Some("D1"), &mons), Follow::Refresh);
        assert_eq!(follow((10.0, 10.0), Some("GONE"), &mons), Follow::Move);
        assert_eq!(follow((10.0, 10.0), Some("D1"), &[]), Follow::Refresh);
    }

    #[test]
    fn a_follow_sequence_with_injected_cursors() {
        // The cursor walks D1, D1, D2, D2, D1; the overlay is placed twice after the start.
        let mons = home();
        let mut current: Option<String> = None;
        let mut placed = vec![];
        for c in [
            (10.0, 10.0),
            (900.0, 5.0),
            (3500.0, 5.0),
            (5000.0, 700.0),
            (20.0, 20.0),
        ] {
            if follow(c, current.as_deref(), &mons) == Follow::Move {
                let t = at(MID, c, &mons);
                placed.push((t.monitor.clone(), point(&t, 1.0)));
                current = Some(t.monitor);
            }
        }
        assert_eq!(
            placed,
            vec![
                ("D1".to_string(), (860, 696)),
                ("D2".to_string(), (4080, 696)),
                ("D1".to_string(), (860, 696)),
            ]
        );
    }

    #[test]
    fn old_position_becomes_an_anchor() {
        let mons = home();
        // window top-left 100,200 on D2; the status dot sits 15,16 logical px in
        let old = Saved {
            monitor: "D2".into(),
            x: 100,
            y: 200,
        };
        let a = migrate(&old, (15.0, 16.0), &mons).unwrap();
        // point (3440+115, 216) in D2's work area 2560 x 1392
        assert_eq!((a.x, a.y), (4.49, 15.52));
        let t = target(
            Some(a),
            (15.0, 16.0),
            (150.0, 32.0),
            Some((4000.0, 5.0)),
            None,
            &mons,
        )
        .unwrap();
        assert_eq!((t.x, t.y), (3540, 200), "the same spot on the same monitor");
        // at 1.5 DPI the origin counts in physical px
        let scaled = vec![mon("S", 0, 0, 2880, 1620, 1.5, true)];
        let old = Saved {
            monitor: "S".into(),
            x: 150,
            y: 60,
        };
        let a = migrate(&old, (15.0, 16.0), &scaled).unwrap();
        let t = target(Some(a), (15.0, 16.0), (150.0, 32.0), None, None, &scaled).unwrap();
        assert_eq!((t.x, t.y), (150, 60));
    }

    #[test]
    fn old_position_on_a_missing_monitor_is_dropped() {
        let old = Saved {
            monitor: "GONE".into(),
            x: 1,
            y: 2,
        };
        assert_eq!(migrate(&old, (15.0, 16.0), &home()), None);
    }

    #[test]
    fn snaps_to_the_centre_within_the_zone() {
        let at = |x| Anchor { x, y: 80.0 };
        assert_eq!(snap_centre(at(51.9), 2.0), (at(50.0), true));
        assert_eq!(snap_centre(at(48.0), 2.0), (at(50.0), true));
        assert_eq!(snap_centre(at(47.9), 2.0), (at(47.9), false));
        assert_eq!(snap_centre(at(10.0), 2.0).0.y, 80.0, "only x snaps");
    }

    #[test]
    fn a_dragged_window_is_held_on_the_centre_line_of_its_monitor() {
        let mons = home();
        // D2: centre line at 3440 + 1280 = 4720, zone 2 % of 2560 = 51.2 px either side.
        let left = |centre: i32| centre - 36;
        assert_eq!(
            snap_x(left(4720 + 51), 900, ORIGIN, &mons, 2.0),
            Some(left(4720))
        );
        assert_eq!(
            snap_x(left(4720 - 51), 900, ORIGIN, &mons, 2.0),
            Some(left(4720))
        );
        assert_eq!(
            snap_x(left(4720 + 52), 900, ORIGIN, &mons, 2.0),
            None,
            "outside the zone"
        );
        // D1 has its own line (1720) and zone (68.8 px).
        assert_eq!(
            snap_x(left(1720 - 68), 900, ORIGIN, &mons, 2.0),
            Some(left(1720))
        );
        assert_eq!(
            snap_x(left(1720), 5000, ORIGIN, &mons, 2.0),
            None,
            "on no monitor"
        );
        // At 150 % the origin is 54 physical px from the left edge.
        let hi = [mon("D", 0, 0, 3840, 2160, 1.5, true)];
        assert_eq!(snap_x(1900, 900, ORIGIN, &hi, 2.0), Some(1920 - 54));
        // The snapped window becomes the centre anchor.
        let x = snap_x(left(4700), 900, ORIGIN, &mons, 2.0).unwrap();
        let a = to_anchor(x, 900, ORIGIN, &mons).unwrap();
        assert!(snap_centre(a, 0.05).1, "{a:?}");
    }
}
