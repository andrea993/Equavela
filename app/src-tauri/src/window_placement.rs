//! Where a new application window opens: the size and position of the last window closed, kept
//! in a small JSON file of its own in the app config directory, so the settings the interface
//! writes never drop it.

use equavela_core::worksheet_writer::write_file_atomic;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// File name inside the app config directory.
pub const PLACEMENT_FILE: &str = "window.json";

/// How far a new window moves right and down from the window in front.
pub const OFFSET: f64 = 32.0;

/// Within this distance of the window in front, a new window would cover it.
pub const NEAR: f64 = 16.0;

/// The outer position and inner size of a window, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Placement {
    fn valid(&self) -> bool {
        [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite())
            && self.width >= 200.0
            && self.height >= 150.0
    }
}

/// The saved placement; `None` when there is none or it cannot be read.
pub fn load(dir: &Path) -> Option<Placement> {
    let bytes = std::fs::read(dir.join(PLACEMENT_FILE)).ok()?;
    let placement: Placement = serde_json::from_slice(&bytes).ok()?;
    placement.valid().then_some(placement)
}

pub fn store(dir: &Path, placement: Placement) -> Result<(), String> {
    if !placement.valid() {
        return Err("not a usable window placement".into());
    }
    std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
    let text = serde_json::to_string_pretty(&placement).map_err(|error| error.to_string())?;
    write_file_atomic(&dir.join(PLACEMENT_FILE), &text).map_err(|error| error.to_string())
}

/// Where a new window opens: at the saved placement, unless that covers the window in front,
/// which it then follows by [`OFFSET`]; without a saved placement, at `default_size`, offset from
/// the window in front. `on_screen` says whether a position is on some screen. `None` as position:
/// the system places the window.
pub fn place(
    saved: Option<Placement>,
    front: Option<(f64, f64)>,
    default_size: (f64, f64),
    on_screen: impl Fn(f64, f64) -> bool,
) -> (Option<(f64, f64)>, (f64, f64)) {
    let size = saved.map_or(default_size, |p| (p.width, p.height));
    let after_front = front.map(|(x, y)| (x + OFFSET, y + OFFSET));
    let position = match saved {
        Some(p) if on_screen(p.x, p.y) => match front {
            Some((fx, fy)) if (p.x - fx).abs() <= NEAR && (p.y - fy).abs() <= NEAR => after_front,
            _ => Some((p.x, p.y)),
        },
        _ => after_front,
    };
    (position, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: Placement = Placement {
        x: 100.0,
        y: 80.0,
        width: 900.0,
        height: 700.0,
    };
    const DEFAULT: (f64, f64) = (1280.0, 800.0);
    fn anywhere(_: f64, _: f64) -> bool {
        true
    }

    #[test]
    fn a_new_window_opens_where_the_last_one_closed() {
        let placed = place(Some(SAVED), Some((600.0, 400.0)), DEFAULT, anywhere);
        assert_eq!(placed, (Some((100.0, 80.0)), (900.0, 700.0)));
    }

    #[test]
    fn it_does_not_cover_the_window_in_front() {
        let placed = place(Some(SAVED), Some((110.0, 70.0)), DEFAULT, anywhere);
        assert_eq!(placed, (Some((142.0, 102.0)), (900.0, 700.0)));
    }

    #[test]
    fn without_a_saved_placement_it_follows_the_window_in_front() {
        assert_eq!(
            place(None, Some((10.0, 20.0)), DEFAULT, anywhere),
            (Some((42.0, 52.0)), DEFAULT)
        );
        assert_eq!(place(None, None, DEFAULT, anywhere), (None, DEFAULT));
    }

    #[test]
    fn a_position_off_every_screen_is_not_used() {
        let placed = place(Some(SAVED), Some((10.0, 20.0)), DEFAULT, |_, _| false);
        assert_eq!(placed, (Some((42.0, 52.0)), (900.0, 700.0)));
    }

    #[test]
    fn the_placement_round_trips_and_bad_files_give_none() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), None);
        store(dir.path(), SAVED).unwrap();
        assert_eq!(load(dir.path()), Some(SAVED));
        std::fs::write(dir.path().join(PLACEMENT_FILE), "{ broken").unwrap();
        assert_eq!(load(dir.path()), None);
        let tiny = Placement {
            width: 10.0,
            ..SAVED
        };
        assert!(store(dir.path(), tiny).is_err());
    }
}
