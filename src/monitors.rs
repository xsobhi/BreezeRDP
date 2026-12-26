//! Several monitors: in full screen each monitor here becomes one over there.
//! The window covers all of them, so its pixels are those of the whole desktop.
use anyhow::{Result, ensure};
use ironrdp_displaycontrol::pdu::{DisplayControlMonitorLayout, MonitorLayoutEntry};

/// Left, top, right, bottom. The main monitor starts at 0, 0.
pub type Place = [i32; 4];

/// The desktop that the viewer wants from the server.
#[derive(Clone, Debug, PartialEq)]
pub enum Want {
    Size(u32, u32),
    /// The main monitor comes first.
    Monitors(Vec<Place>),
}

/// The smallest rectangle with all of them.
pub fn around(places: &[Place]) -> Place {
    places.iter().fold([0; 4], |all, p| {
        [
            all[0].min(p[0]),
            all[1].min(p[1]),
            all[2].max(p[2]),
            all[3].max(p[3]),
        ]
    })
}

/// What the server gets: no monitor has more than `edge` pixels on its longer side.
/// None if that is not possible for all of them together.
pub fn shrunk(places: &[Place], edge: u32) -> Option<Vec<Place>> {
    let longest = places
        .iter()
        .map(|p| (p[2] - p[0]).max(p[3] - p[1]))
        .max()?;
    let edge = i64::from(longest.min(edge as i32));
    // Neighbours share an edge, and it stays shared. Sizes must be even.
    let fit = |at: i32| (i64::from(at) * edge / i64::from(longest.max(1))) as i32 & !1;
    let places: Vec<Place> = places.iter().map(|p| p.map(fit)).collect();
    let [left, top, right, bottom] = around(&places);
    let (width, height) = (i64::from(right - left), i64::from(bottom - top));
    // As much as `client::framebuffer` takes.
    let fits = width.max(height) <= 8192 * 2 && width * height <= 16_777_216;
    (fits && layout(&places).is_ok()).then_some(places)
}

pub fn layout(places: &[Place]) -> Result<DisplayControlMonitorLayout> {
    let mut list = Vec::new();
    for [left, top, right, bottom] in places {
        ensure!(right > left && bottom > top, "Empty monitor");
        let (width, height) = ((right - left) as u32, (bottom - top) as u32);
        list.push(if list.is_empty() {
            MonitorLayoutEntry::new_primary(width, height)?
        } else {
            MonitorLayoutEntry::new_secondary(width, height)?.with_position(*left, *top)?
        });
    }
    Ok(DisplayControlMonitorLayout::new(&list)?)
}

/// The monitors of this computer.
#[cfg(windows)]
pub fn here() -> Vec<Place> {
    type Each = unsafe extern "system" fn(isize, isize, *const Place, isize) -> i32;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn EnumDisplayMonitors(dc: isize, clip: *const Place, each: Each, data: isize) -> i32;
    }
    unsafe extern "system" fn each(_: isize, _: isize, place: *const Place, data: isize) -> i32 {
        // SAFETY: the rectangle is alive during this call, and `data` is the
        // list below, which nothing else uses meanwhile.
        unsafe { (*(data as *mut Vec<Place>)).push(*place) };
        1
    }
    let mut places: Vec<Place> = Vec::new();
    // SAFETY: the calls come before this one returns.
    unsafe { EnumDisplayMonitors(0, std::ptr::null(), each, &raw mut places as isize) };
    places.sort_by_key(|p| p[..2] != [0, 0]);
    places
}

#[cfg(not(windows))]
pub fn here() -> Vec<Place> {
    Vec::new()
}

#[test]
fn neighbours_stay_neighbours() {
    // A 4K screen in the middle, a small one left of it and a tall one right.
    let places = [
        [0, 0, 3840, 2160],
        [-1366, 300, 0, 1068],
        [3840, -400, 5040, 1520],
    ];
    assert_eq!(around(&places), [-1366, -400, 5040, 2160]);
    assert_eq!(shrunk(&places, 4096).unwrap(), places);
    let small = shrunk(&places, 1600).unwrap();
    assert_eq!(small[0], [0, 0, 1600, 900]);
    assert!(small[1][2] == 0 && small[2][0] == 1600);
    assert!(small.iter().flatten().all(|at| at % 2 == 0));
    assert_eq!(layout(&small).unwrap().monitors().len(), 3);
    // Three 4K screens are too much, and so are screens that do not touch.
    let wide = [0, 1, 2].map(|i| [i * 3840, 0, (i + 1) * 3840, 2160]);
    assert!(shrunk(&wide, 4096).is_none() && shrunk(&wide, 1600).is_some());
    assert!(shrunk(&[[0, 0, 800, 600], [900, 0, 1700, 600]], 4096).is_none());
    assert!(shrunk(&[], 4096).is_none());
}
