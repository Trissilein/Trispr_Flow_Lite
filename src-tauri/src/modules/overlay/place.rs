//! Where the overlay window goes. Pure integer math on physical pixels; the
//! caller turns Tauri monitors into `Mon`. A saved position is a monitor name
//! plus the offset of the window's top-left corner from that monitor's origin,
//! so it survives a changed monitor layout as long as the monitor exists.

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
    fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && px < self.right() && py >= self.y && py < self.bottom()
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

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Saved {
    pub monitor: String,
    pub x: i32,
    pub y: i32,
}

/// Distance from the bottom of the work area for the default position, logical pixels.
const BOTTOM_MARGIN: f64 = 24.0;

fn phys(logical: (f64, f64), scale: f64) -> (i32, i32) {
    (
        ((logical.0 * scale).round() as i32).max(1),
        ((logical.1 * scale).round() as i32).max(1),
    )
}

/// Keep a `w` x `h` window inside `area`. A window larger than the area sticks to its top-left.
pub fn clamp_into(x: i32, y: i32, w: i32, h: i32, area: Rect) -> (i32, i32) {
    (
        x.clamp(area.x, (area.right() - w).max(area.x)),
        y.clamp(area.y, (area.bottom() - h).max(area.y)),
    )
}

/// Usable area of a monitor; the full bounds when the work area is empty.
fn area(m: &Mon) -> Rect {
    if m.work.w > 0 && m.work.h > 0 {
        m.work
    } else {
        m.bounds
    }
}

/// Top-left position for a window of `logical` size. `None` when there is no monitor at all.
pub fn resolve(saved: Option<&Saved>, logical: (f64, f64), mons: &[Mon]) -> Option<(i32, i32)> {
    if let Some(s) = saved {
        if let Some(m) = mons.iter().find(|m| m.name == s.monitor) {
            let (w, h) = phys(logical, m.scale);
            return Some(clamp_into(
                m.bounds.x + s.x,
                m.bounds.y + s.y,
                w,
                h,
                area(m),
            ));
        }
    }
    safe_position(logical, mons)
}

/// The fallback: bottom centre of the primary monitor's work area.
pub fn safe_position(logical: (f64, f64), mons: &[Mon]) -> Option<(i32, i32)> {
    let m = mons.iter().find(|m| m.primary).or_else(|| mons.first())?;
    let a = area(m);
    let (w, h) = phys(logical, m.scale);
    let margin = (BOTTOM_MARGIN * m.scale).round() as i32;
    Some(clamp_into(
        a.x + (a.w - w) / 2,
        a.bottom() - h - margin,
        w,
        h,
        a,
    ))
}

/// Turn a window position into what is stored. The monitor is the one that
/// holds the window's centre; `None` when the centre is on no monitor.
pub fn to_saved(x: i32, y: i32, w: i32, h: i32, mons: &[Mon]) -> Option<Saved> {
    let (cx, cy) = (x + w / 2, y + h / 2);
    let m = mons.iter().find(|m| m.bounds.contains(cx, cy))?;
    Some(Saved {
        monitor: m.name.clone(),
        x: x - m.bounds.x,
        y: y - m.bounds.y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (f64, f64) = (100.0, 32.0);

    fn mon(name: &str, x: i32, y: i32, w: i32, h: i32, primary: bool) -> Mon {
        Mon {
            name: name.into(),
            bounds: Rect { x, y, w, h },
            // 48 px taskbar at the bottom
            work: Rect { x, y, w, h: h - 48 },
            scale: 1.0,
            primary,
        }
    }

    /// The home PC: DISPLAY1 primary at the origin, DISPLAY2 to the right.
    fn home() -> Vec<Mon> {
        vec![
            mon("D1", 0, 0, 3440, 1440, true),
            mon("D2", 3440, 0, 2560, 1440, false),
        ]
    }

    fn saved(name: &str, x: i32, y: i32) -> Saved {
        Saved {
            monitor: name.into(),
            x,
            y,
        }
    }

    #[test]
    fn saved_position_on_an_existing_monitor_is_kept() {
        let p = resolve(Some(&saved("D2", 100, 200)), SIZE, &home());
        assert_eq!(p, Some((3540, 200)));
    }

    #[test]
    fn missing_monitor_falls_back_to_the_primary_bottom_centre() {
        let p = resolve(Some(&saved("GONE", 100, 200)), SIZE, &home());
        // work area 3440 x 1392: centred, 24 px above its bottom
        assert_eq!(p, Some(((3440 - 100) / 2, 1392 - 32 - 24)));
    }

    #[test]
    fn no_saved_position_uses_the_safe_one() {
        assert_eq!(resolve(None, SIZE, &home()), safe_position(SIZE, &home()));
    }

    #[test]
    fn offsets_outside_the_monitor_are_clamped_inside() {
        // monitor shrank: stored offset is now off the screen
        let p = resolve(Some(&saved("D2", 9000, -50)), SIZE, &home()).unwrap();
        assert_eq!(p, (3440 + 2560 - 100, 0));
        let q = resolve(Some(&saved("D2", 100, 5000)), SIZE, &home()).unwrap();
        assert_eq!(q, (3540, 1392 - 32), "stays above the taskbar");
    }

    #[test]
    fn scale_changes_the_physical_size() {
        let mut m = home();
        m[1].scale = 1.5;
        // 150 x 48 physical; right edge of the work area
        let p = resolve(Some(&saved("D2", 9000, 0)), SIZE, &m).unwrap();
        assert_eq!(p.0, 3440 + 2560 - 150);
    }

    #[test]
    fn monitor_left_of_the_primary_has_negative_coordinates() {
        let mons = vec![
            mon("D1", 0, 0, 1920, 1080, true),
            mon("D0", -1920, 0, 1920, 1080, false),
        ];
        assert_eq!(
            resolve(Some(&saved("D0", 50, 60)), SIZE, &mons),
            Some((-1870, 60))
        );
        let s = to_saved(-1870, 60, 100, 32, &mons).unwrap();
        assert_eq!(s, saved("D0", 50, 60));
    }

    #[test]
    fn to_saved_picks_the_monitor_of_the_centre() {
        let mons = home();
        // top-left just left of D2, but the centre is on D2
        let s = to_saved(3400, 10, 100, 32, &mons).unwrap();
        assert_eq!(s, saved("D2", -40, 10));
        // fully off every monitor
        assert_eq!(to_saved(-5000, 0, 100, 32, &mons), None);
    }

    #[test]
    fn save_then_resolve_round_trips() {
        let mons = home();
        let s = to_saved(3600, 700, 100, 32, &mons).unwrap();
        assert_eq!(resolve(Some(&s), SIZE, &mons), Some((3600, 700)));
    }

    #[test]
    fn work_area_missing_uses_the_bounds() {
        let mut m = mon("D1", 0, 0, 1000, 800, true);
        m.work = Rect {
            x: 0,
            y: 0,
            w: 0,
            h: 0,
        };
        assert_eq!(safe_position(SIZE, &[m]), Some((450, 800 - 32 - 24)));
    }

    #[test]
    fn no_monitors_no_position() {
        assert_eq!(resolve(None, SIZE, &[]), None);
    }

    #[test]
    fn a_window_larger_than_the_area_sticks_to_the_top_left() {
        let a = Rect {
            x: 10,
            y: 20,
            w: 50,
            h: 30,
        };
        assert_eq!(clamp_into(500, 500, 100, 100, a), (10, 20));
    }

    #[test]
    fn first_monitor_is_primary_when_none_is_marked() {
        let mons = vec![
            mon("A", 0, 0, 1000, 800, false),
            mon("B", 1000, 0, 1000, 800, false),
        ];
        assert_eq!(safe_position(SIZE, &mons).unwrap().0, 450);
    }
}
