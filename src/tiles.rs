//! Decides what to send for the parts of the desktop that differ from what the
//! client shows, cheapest first: a fill, a copy of what it already has, a
//! picture from its cache, exact text, and for photos a rough picture that is
//! made exact when nothing else is waiting.
//!
//! A large change is a scene: drawn on a second surface the client does not
//! show, and copied to the visible one in a single step when it is complete.
//! Small changes go to the visible surface meanwhile.
use crate::delta::Rect;
use std::{
    collections::HashMap,
    hash::Hasher,
    time::{Duration, Instant},
};

pub const TILE: usize = 64;
const OPAQUE: u32 = 0xff00_0000;
/// Exact photos take about this many bytes per pixel, until some were made.
const PHOTO_BYTES: f64 = 2.4;
/// A photo that can be exact within this time is never sent rough.
const INSTANT: f64 = 0.05;
/// Quiet time before a rough tile gets better, and before it gets exact. The
/// last step can hardly be seen and costs most, so not for a page passed by.
const REFINE: [Duration; 2] = [Duration::from_millis(200), Duration::from_millis(3000)];
/// The same for text, which looks bad when it is rough, and for everything if
/// the line makes it exact within `SOON` seconds.
const SHARPEN: Duration = Duration::from_millis(100);
const SOON: f64 = 1.;
/// This many tiles with a large change make a scene.
const MANY: usize = 6;
/// A scene is exact if that takes no longer than this, in seconds.
const EXACT_TIME: f64 = 0.15;
/// All that is rough gets better in one step if the line needs no more seconds
/// for it, and otherwise in parts that take about so long. Small ones look like a
/// curtain of boxes on a slow line. What the user does goes between.
const AT_ONCE: f64 = 2.5;
const PART: f64 = 1.;
const EXACT_VIDEO: f64 = 0.02;
/// The better of the two rough pictures is taken up to this time.
const ROUGH_TIME: f64 = 0.2;
/// How long a scene still follows what changes in it, and when the rest of
/// it is sent as small as possible.
const FOLLOW: Duration = Duration::from_millis(100);
/// Unchanged parts that are copied along to show a scene as one rectangle.
const GAPS: usize = 40;
/// A complete scene waits this long for another look.
const LOOK: Duration = Duration::from_millis(16);
const LATE: Duration = Duration::from_millis(250);
/// Bytes per second until the line is measured.
const UNMEASURED: f64 = 125_000.;
/// So many tiles that keep changing for this long are a video.
const FILM: usize = 4;
const FILM_START: Duration = Duration::from_millis(500);
/// Shortest time between its pictures, then the same on a slow line, and quiet
/// time until it is over.
const FILM_FRAME: [Duration; 2] = [Duration::from_millis(16), Duration::from_millis(40)];
/// Bytes per second below which a video leaves more of the line to the rest.
pub const THIN: f64 = 125_000.;
const FILM_END: Duration = Duration::from_secs(1);
/// Quiet time before the client keeps a copy of a tile.
const KEEP: Duration = Duration::from_millis(1000);
/// Tiles below this many runs of colour are cheaper to send than to keep.
const WORTH_KEEPING: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quality {
    /// The client has nothing here yet.
    Unknown,
    /// The least that shows what is there.
    Coarse,
    Rough,
    Fine,
    Exact,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Flat(u32),
    Text { runs: usize },
    Photo,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Op {
    Fill {
        color: u32,
        rects: Vec<Rect>,
    },
    /// Move pixels the client already shows.
    Copy {
        from: Rect,
        x: usize,
        y: usize,
    },
    /// Draw a kept tile.
    Paste {
        slot: u16,
        x: usize,
        y: usize,
    },
    /// Keep a tile the client shows exactly.
    Keep {
        slot: u16,
        key: u64,
        rect: Rect,
    },
    Text(Rect),
    /// One whole tile, approximate.
    Photo {
        rect: Rect,
        quality: Quality,
    },
    /// Copy these parts of the visible surface to the hidden one.
    Stage(Vec<Rect>),
    /// Copy `gaps` of the visible surface to the hidden one, then `rects` of
    /// the hidden surface to the visible one. `since` is when the desktop
    /// changed.
    Show {
        gaps: Vec<Rect>,
        rects: Vec<Rect>,
        since: Option<Instant>,
    },
    /// Any pixels, exact.
    Exact(Rect),
    /// The next picture of the video in `area`. Only `rects` are shown.
    Film {
        area: Rect,
        rects: Vec<Rect>,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Next {
    Op(Op),
    /// Nothing now, but something at this time from now.
    Later(Duration),
    Nothing,
}

#[derive(Clone, Copy)]
struct Tile {
    /// Part that differs from the client.
    dirty: Option<Rect>,
    kind: Kind,
    quality: Quality,
    changed: Instant,
    /// Rises with every large change and halves each second: video is hot.
    heat: f32,
    heated: Instant,
    play: Play,
    touched: bool,
    kept: bool,
    /// Grows with each time a tile is sent.
    turn: u64,
    /// Part of the scene: drawn on the hidden surface.
    staged: bool,
    /// `later` has something newer than the scene.
    newer: bool,
    /// What the visible surface has while a better picture is drawn.
    before: Quality,
}

/// Like the heat, but without what only moved.
#[derive(Clone, Copy)]
struct Play {
    level: f32,
    last: Instant,
    since: Instant,
}

impl Play {
    fn new(at: Instant) -> Self {
        Self {
            level: 0.,
            last: at,
            since: at,
        }
    }

    fn now(&self, at: Instant) -> f32 {
        self.level * 0.5f32.powf(at.saturating_duration_since(self.last).as_secs_f32())
    }

    fn warm(&mut self, at: Instant) {
        self.level = self.now(at);
        if self.level < 0.5 {
            self.since = at;
        }
        (self.level, self.last) = (self.level + 1., at);
    }

    /// More than one and a half large changes a second.
    fn hot(&self, at: Instant) -> bool {
        self.now(at) > 2.5 && at.saturating_duration_since(self.since) >= FILM_START
    }
}

/// What is drawn on the hidden surface.
#[derive(Clone, Copy)]
struct Scene {
    started: Instant,
    /// When the desktop changed. None if this only improves what is there.
    since: Option<Instant>,
    /// Video, where the next picture matters more than this one.
    moving: bool,
    /// Its tiles do not follow the desktop any more.
    frozen: bool,
    /// The last look found nothing new in it. Programs draw in several steps,
    /// and on a fast line the first one would be shown alone.
    quiet: bool,
    quality: Quality,
}

/// A part of the screen that keeps changing, made of whole tiles.
// shortcut: only one at a time. Two videos side by side are sent as pictures.
#[derive(Clone, Copy)]
struct Film {
    area: Rect,
    sent: Option<Instant>,
    changed: Instant,
}

/// What the client keeps in its bitmap cache, by content.
#[derive(Default)]
struct Kept {
    /// Key and last use. Slot numbers start at 1.
    slots: Vec<(u64, u64)>,
    by_key: HashMap<u64, u16>,
    clock: u64,
}

impl Kept {
    fn find(&mut self, key: u64) -> Option<u16> {
        let slot = *self.by_key.get(&key)?;
        self.clock += 1;
        self.slots[usize::from(slot) - 1].1 = self.clock;
        Some(slot)
    }

    /// A free slot, or the one unused for longest.
    fn place(&mut self, key: u64) -> Option<u16> {
        let index = (0..self.slots.len()).min_by_key(|&i| self.slots[i].1)?;
        self.put(index, key);
        Some(index as u16 + 1)
    }

    fn put(&mut self, index: usize, key: u64) {
        let slot = index as u16 + 1;
        let old = self.slots[index].0;
        if self.by_key.get(&old) == Some(&slot) {
            self.by_key.remove(&old);
        }
        self.clock += 1;
        self.slots[index] = (key, self.clock);
        self.by_key.insert(key, slot);
    }
}

pub struct Canvas {
    pub width: usize,
    pub height: usize,
    cols: usize,
    /// The desktop as last read.
    now: Vec<u32>,
    /// What the client shows, or for rough tiles what it stands for.
    client: Vec<u32>,
    tiles: Vec<Tile>,
    queue: Vec<usize>,
    kept: Kept,
    sweep: usize,
    turn: u64,
    /// The client takes approximate pictures.
    pub rough: bool,
    /// The client has a second surface.
    pub stages: bool,
    /// Compressed text takes about this many bytes per run of colour.
    pub run_bytes: f64,
    /// The client is far away. In a house a slow line only means a busy computer.
    pub far: bool,
    /// Where the user points. What is near it gets sharp first.
    pub focus: Option<(usize, usize)>,
    /// Bytes for a pixel of an exact photo.
    pub photo_bytes: f64,
    scene: Option<Scene>,
    /// The desktop for tiles of a frozen scene.
    later: Vec<u32>,
    /// First large change that waits for the end of the scene.
    held: Option<Instant>,
    /// Both sides can do video.
    pub films: bool,
    film: Option<Film>,
}

impl Canvas {
    /// `slots` is how many tiles the client can keep.
    pub fn new(width: usize, height: usize, slots: usize) -> Self {
        let cols = width.div_ceil(TILE);
        let blank = Tile {
            dirty: None,
            kind: Kind::Photo,
            quality: Quality::Unknown,
            changed: Instant::now(),
            heat: 0.,
            heated: Instant::now(),
            play: Play::new(Instant::now()),
            touched: true,
            kept: false,
            turn: 0,
            staged: false,
            newer: false,
            before: Quality::Unknown,
        };
        Self {
            width,
            height,
            cols,
            now: vec![OPAQUE; width * height],
            client: vec![0; width * height],
            tiles: vec![blank; cols * height.div_ceil(TILE)],
            queue: Vec::new(),
            kept: Kept {
                slots: vec![(0, 0); slots],
                ..Kept::default()
            },
            sweep: 0,
            turn: 0,
            rough: true,
            stages: false,
            run_bytes: 1.5,
            focus: None,
            far: false,
            photo_bytes: PHOTO_BYTES,
            scene: None,
            later: Vec::new(),
            held: None,
            films: false,
            film: None,
        }
    }

    /// Another screen size. The client still has what it kept.
    pub fn resized(&mut self, width: usize, height: usize) {
        let (kept, rough) = (std::mem::take(&mut self.kept), self.rough);
        *self = Self {
            kept,
            rough,
            films: self.films,
            photo_bytes: self.photo_bytes,
            stages: self.stages,
            focus: self.focus,
            far: self.far,
            ..Self::new(width, height, 0)
        };
    }

    /// The client asks for the whole desktop again.
    pub fn forget(&mut self) {
        self.end_scene();
        self.film = None;
        for tile in &mut self.tiles {
            tile.quality = Quality::Unknown;
            tile.touched = true;
        }
    }

    /// The client still has these tiles from an earlier connection.
    pub fn remember(&mut self, kept: Vec<(u64, u16)>) {
        for (key, slot) in kept {
            self.kept.put(usize::from(slot) - 1, key);
        }
    }

    /// Take over pixels that were read from the screen.
    pub fn update(&mut self, r: Rect, pixels: &[u32], at: Instant) {
        for (row, line) in pixels.chunks_exact(r.w).take(r.h).enumerate() {
            let y = r.y + row;
            let mut x = r.x;
            while x < r.x + r.w {
                let end = ((x / TILE + 1) * TILE).min(r.x + r.w);
                let i = y / TILE * self.cols + x / TILE;
                let frozen = self.tiles[i].staged && self.scene.is_some_and(|s| s.frozen);
                let screen = if frozen {
                    &mut self.later
                } else {
                    &mut self.now
                };
                let old = &mut screen[y * self.width + x..y * self.width + end];
                let mut changed = 0;
                for (old, new) in old.iter_mut().zip(&line[x - r.x..end - r.x]) {
                    let new = new | OPAQUE;
                    changed |= *old ^ new;
                    *old = new;
                }
                if changed != 0 {
                    let tile = &mut self.tiles[i];
                    tile.changed = at;
                    if frozen {
                        tile.newer = true;
                        self.held.get_or_insert(at);
                    } else {
                        tile.touched = true;
                        if self.scene.is_some_and(|s| s.since.is_none()) {
                            self.unstage(i);
                        }
                    }
                }
                x = end;
            }
        }
    }

    pub fn tile_rect(&self, index: usize) -> Rect {
        let (x, y) = (index % self.cols * TILE, index / self.cols * TILE);
        Rect {
            x,
            y,
            w: TILE.min(self.width - x),
            h: TILE.min(self.height - y),
        }
    }

    fn rows(&self, r: Rect) -> impl Iterator<Item = &[u32]> + Clone {
        (r.y..r.y + r.h).map(move |y| &self.now[y * self.width + r.x..y * self.width + r.x + r.w])
    }

    /// Pixels of the desktop as 0xffRRGGBB, row after row.
    pub fn pixels(&self, r: Rect) -> Vec<u32> {
        self.rows(r).flatten().copied().collect()
    }

    fn differing(&self, r: Rect) -> Option<Rect> {
        let (mut left, mut right, mut top, mut bottom) = (r.w, 0, r.h, 0);
        for (row, new) in self.rows(r).enumerate() {
            let from = (r.y + row) * self.width + r.x;
            let old = &self.client[from..from + r.w];
            if old == new {
                continue;
            }
            top = top.min(row);
            bottom = row + 1;
            let differs = |(a, b): (&u32, &u32)| a != b;
            left = left.min(old.iter().zip(new).position(differs).unwrap_or(r.w));
            right = right.max(old.iter().zip(new).rposition(differs).map_or(0, |x| x + 1));
        }
        (left < right).then(|| Rect {
            x: r.x + left,
            y: r.y + top,
            w: right - left,
            h: bottom - top,
        })
    }

    fn look(&self, r: Rect) -> Kind {
        // Count colours until there are too many to matter.
        const COLORS: usize = 128;
        let mut table = [(0u32, 0u32); 256];
        let (mut colors, mut runs, mut last) = (0, 0, 0);
        for &pixel in self.rows(r).flatten() {
            if pixel != last {
                runs += 1;
                last = pixel;
            }
            let mut at = (pixel.wrapping_mul(0x9e37_79b1) >> 24) as usize;
            loop {
                let (color, count) = &mut table[at];
                if *color == pixel {
                    *count += 1;
                } else if *color == 0 && colors < COLORS {
                    (*color, *count) = (pixel, 1);
                    colors += 1;
                } else if *color != 0 {
                    at = (at + 1) % 256;
                    continue;
                }
                break;
            }
        }
        let area = r.w * r.h;
        let main = table.iter().map(|c| c.1).max().unwrap_or(0) as usize;
        if runs == 1 {
            Kind::Flat(last)
        } else if area >= 1000 && colors == COLORS && main * 10 < area * 3 && runs * 3 > area {
            Kind::Photo
        } else {
            Kind::Text { runs }
        }
    }

    fn key(&self, r: Rect) -> u64 {
        // A wrong match would show wrong pixels, so this is no quick checksum.
        #[allow(deprecated)]
        let mut hash = std::hash::SipHasher::new();
        hash.write_usize(r.w);
        for row in self.rows(r) {
            // SAFETY: plain integers seen as bytes, within the same slice.
            hash.write(unsafe {
                std::slice::from_raw_parts(row.as_ptr().cast(), std::mem::size_of_val(row))
            });
        }
        hash.finish()
    }

    /// Compare what was read with what the client has and plan the work. The
    /// commands returned have to be sent before anything else.
    pub fn settle(&mut self, at: Instant, speed: Option<f64>) -> Vec<Op> {
        let mut touched: Vec<usize> = (0..self.tiles.len())
            .filter(|&i| self.tiles[i].touched)
            .collect();
        if let Some(scene) = &mut self.scene {
            scene.quiet = touched.is_empty();
        }
        if touched.is_empty() {
            return Vec::new();
        }
        for &i in &touched {
            let whole = self.tile_rect(i);
            let dirty = if self.tiles[i].quality == Quality::Unknown {
                Some(whole)
            } else {
                self.differing(whole)
            };
            let tile = &mut self.tiles[i];
            tile.dirty = dirty;
            tile.touched = false;
            tile.kept = false;
        }
        let mut large: Vec<usize> = touched.iter().copied().filter(|&i| self.large(i)).collect();
        self.watch(&mut touched, &mut large, at);
        if self.scene.is_some_and(|s| s.frozen) {
            self.hold(&mut touched, &mut large, at);
        }
        for &i in &large {
            let tile = &mut self.tiles[i];
            let past = at.saturating_duration_since(tile.heated).as_secs_f32();
            tile.heat = tile.heat * 0.5f32.powf(past) + 1.;
            tile.heated = at;
        }
        let changed = large.clone();
        let mut added = self.cast(&touched, &large, at);
        large.retain(|&i| self.tiles[i].quality != Quality::Unknown);
        let mut copies = Vec::new();
        let mut review = touched;
        if large.len() >= MANY {
            copies = self.scrolled(&large);
            for copy in &copies {
                let Op::Copy { from, x, y } = *copy else {
                    continue;
                };
                if self.scene.is_some_and(|s| s.since.is_some()) {
                    for i in self.over(from).chain(self.over(Rect { x, y, ..from })) {
                        if !std::mem::replace(&mut self.tiles[i].staged, true) {
                            added.push(i);
                        }
                    }
                }
            }
            for copy in &copies {
                review.extend(self.moved(copy));
            }
            review.extend(&added);
            review.sort_unstable();
            review.dedup();
        }
        // While something scrolls, the row that comes into view changes each time.
        for i in changed {
            if copies.is_empty() && self.large(i) {
                self.tiles[i].play.warm(at);
            }
        }
        // What the visible surface has there is the start of the hidden one.
        added.retain(|&i| self.tiles[i].quality != Quality::Unknown || !copies.is_empty());
        added.sort_unstable();
        if !added.is_empty() {
            copies.insert(0, Op::Stage(self.areas(&added)));
        }
        for i in review {
            if let Some(dirty) = self.tiles[i].dirty {
                self.tiles[i].kind = self.look(dirty);
            }
        }
        self.plan(at, speed);
        // Small changes first: they are what the user is doing. Video last,
        // and what waited longest first, or its lower half would never move.
        self.queue = (0..self.tiles.len())
            .filter(|&i| self.tiles[i].dirty.is_some() && !self.filmed(i))
            .collect();
        let tiles = &self.tiles;
        let better = self.scene.is_some_and(|s| s.since.is_none());
        self.queue.sort_by_key(|&i| {
            let tile = &tiles[i];
            let area = tile.dirty.map_or(0, |d| d.w * d.h);
            let class = match tile.kind {
                _ if tile.staged => return std::cmp::Reverse((if better { 3 } else { 1 }, 0, i)),
                Kind::Photo if tile.heat > 4. => 2,
                _ if area > TILE * TILE / 2 => 1,
                _ => 0,
            };
            // Popped from the end.
            std::cmp::Reverse((class, tile.turn, i))
        });
        copies
    }

    /// The video takes care of this tile.
    fn filmed(&self, i: usize) -> bool {
        self.film.is_some_and(|f| {
            let r = self.tile_rect(i);
            let (x, y) = (f.area.x..f.area.x + f.area.w, f.area.y..f.area.y + f.area.h);
            x.contains(&r.x) && y.contains(&r.y) && !self.tiles[i].staged
        })
    }

    /// Find where a video plays. Its tiles are taken out of both lists.
    fn watch(&mut self, touched: &mut Vec<usize>, large: &mut Vec<usize>, at: Instant) {
        if !self.films {
            return;
        }
        let hot = |i: usize| self.tiles[i].play.hot(at);
        if let Some(film) = self.film {
            let outside = || large.iter().filter(|&&i| !self.filmed(i));
            let over = at.saturating_duration_since(film.changed) >= FILM_END;
            // Another page, or the video has another place now.
            if over || outside().count() >= MANY || outside().filter(|&&i| hot(i)).count() >= FILM {
                let mut left: Vec<usize> = (0..self.tiles.len())
                    .filter(|&i| self.filmed(i) && self.tiles[i].dirty.is_some())
                    .collect();
                touched.append(&mut left);
                touched.sort_unstable();
                touched.dedup();
                self.film = None;
                for tile in &mut self.tiles {
                    tile.play = Play::new(at);
                }
            }
        } else if self.scene.is_none_or(|s| s.since.is_none())
            && let Some(area) = self.playing(touched, hot)
        {
            // An improvement on its way would be older than the video.
            self.end_scene();
            self.film = Some(Film {
                area,
                sent: None,
                changed: at,
            });
        }
        let count = touched.len();
        touched.retain(|&i| !self.filmed(i));
        large.retain(|&i| !self.filmed(i));
        if let Some(film) = &mut self.film
            && touched.len() < count
        {
            film.changed = at;
        }
    }

    /// The tiles where most of a rectangle is `hot`.
    fn playing(&self, touched: &[usize], hot: impl Fn(usize) -> bool) -> Option<Rect> {
        let found: Vec<(usize, usize)> = (0..self.tiles.len())
            .filter(|&i| hot(i))
            .map(|i| (i % self.cols, i / self.cols))
            .collect();
        let (mut left, mut top) = (usize::MAX, usize::MAX);
        let (mut right, mut bottom) = (0, 0);
        for &(x, y) in &found {
            (left, right) = (left.min(x), right.max(x));
            (top, bottom) = (top.min(y), bottom.max(y));
        }
        if found.len() < FILM || found.len() * 5 < (right - left + 1) * (bottom - top + 1) * 3 {
            return None;
        }
        // Its edges may cover only a little of the tiles around.
        let also = |cols: std::ops::RangeInclusive<usize>,
                    rows: std::ops::RangeInclusive<usize>| {
            touched
                .iter()
                .any(|i| cols.contains(&(i % self.cols)) && rows.contains(&(i / self.cols)))
        };
        let (l, t) = (left.saturating_sub(1), top.saturating_sub(1));
        left -= usize::from(l < left && also(l..=l, top..=bottom));
        right += usize::from(also(right + 1..=right + 1, top..=bottom));
        top -= usize::from(t < top && also(left..=right, t..=t));
        bottom += usize::from(also(left..=right, bottom + 1..=bottom + 1));
        let first = self.tile_rect(top * self.cols + left);
        let last = self.tile_rect(bottom * self.cols + right);
        Some(Rect {
            x: first.x,
            y: first.y,
            w: last.x + last.w - first.x,
            h: last.y + last.h - first.y,
        })
    }

    /// It does not work. What was left to the video is looked at again.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn no_films(&mut self) {
        (self.films, self.film) = (false, None);
        for tile in &mut self.tiles {
            tile.touched |= tile.dirty.is_some();
        }
    }

    /// Where a video plays now.
    #[cfg_attr(windows, allow(dead_code))]
    pub fn film(&self) -> Option<Rect> {
        self.film.map(|f| f.area)
    }

    /// The next picture of the video, or the time until there may be one.
    fn shoot(&mut self, at: Instant, speed: Option<f64>) -> Result<Op, Option<Duration>> {
        let film = self.film.ok_or(None)?;
        let dirty: Vec<usize> = (0..self.tiles.len())
            .filter(|&i| self.tiles[i].dirty.is_some() && self.filmed(i))
            .collect();
        if dirty.is_empty() {
            return Err(None);
        }
        let past = film.sent.map(|sent| at.saturating_duration_since(sent));
        let pace = FILM_FRAME[usize::from(speed.is_none_or(|s| s < THIN))];
        if let Some(wait) = past.and_then(|past| pace.checked_sub(past))
            && !wait.is_zero()
        {
            return Err(Some(wait));
        }
        self.film = Some(Film {
            sent: Some(at),
            ..film
        });
        for &i in &dirty {
            self.commit(self.tile_rect(i));
            self.tiles[i].dirty = None;
            self.tiles[i].quality = Quality::Rough;
        }
        Ok(Op::Film {
            area: film.area,
            rects: self.areas(&dirty),
        })
    }

    /// More than a quarter of the tile changed.
    fn large(&self, i: usize) -> bool {
        let whole = self.tile_rect(i);
        self.tiles[i]
            .dirty
            .is_some_and(|d| d.w * d.h * 4 > whole.w * whole.h)
    }

    /// Changes that belong to a newer picture than the scene wait for its end.
    fn hold(&mut self, touched: &mut Vec<usize>, large: &mut Vec<usize>, at: Instant) {
        let mut seeds: Vec<usize> = (0..self.tiles.len())
            .filter(|&i| self.tiles[i].newer)
            .collect();
        if seeds.is_empty() && large.len() < MANY {
            return;
        }
        seeds.append(large);
        let held = self.near(&seeds, touched);
        for &i in &held {
            self.tiles[i].dirty = None;
            self.tiles[i].touched = true;
            self.held.get_or_insert(at);
        }
        touched.retain(|i| !held.contains(i));
    }

    /// Start a scene or add to one that still follows. Returns what is new.
    fn cast(&mut self, touched: &[usize], large: &[usize], at: Instant) -> Vec<usize> {
        let added = match self.scene {
            _ if !self.stages => return Vec::new(),
            Some(Scene { frozen: true, .. }) => return Vec::new(),
            Some(Scene { since: Some(_), .. }) => {
                let mut seeds = large.to_vec();
                seeds.extend(touched.iter().filter(|&&i| self.tiles[i].staged));
                self.near(&seeds, touched)
            }
            _ if large.len() < MANY => {
                self.held = None;
                return Vec::new();
            }
            _ => {
                self.end_scene();
                // Beside a video, what is typed does not wait for it.
                let hot = large.iter().filter(|&&i| self.tiles[i].heat > 3.).count();
                let moving = hot * 2 > large.len();
                self.scene = Some(Scene {
                    started: at,
                    since: Some(self.held.take().unwrap_or(at)),
                    frozen: moving,
                    moving,
                    quiet: false,
                    quality: Quality::Exact,
                });
                let dirty: Vec<usize> = (0..self.tiles.len())
                    .filter(|&i| self.tiles[i].dirty.is_some() && !self.filmed(i))
                    .collect();
                if moving {
                    self.near(large, &dirty)
                } else {
                    dirty
                }
            }
        };
        let tiles = &mut self.tiles;
        let new = |i: &usize| !std::mem::replace(&mut tiles[*i].staged, true);
        added.into_iter().filter(new).collect()
    }

    /// Those of `among` that are in `seeds` or connected to them.
    fn near(&self, seeds: &[usize], among: &[usize]) -> Vec<usize> {
        let mut hit = vec![false; self.tiles.len()];
        for &i in seeds {
            hit[i] = true;
        }
        let rows = self.tiles.len() / self.cols;
        let mut rest: Vec<usize> = among.iter().copied().filter(|&i| !hit[i]).collect();
        loop {
            let count = rest.len();
            rest.retain(|&i| {
                let (row, col) = (i / self.cols, i % self.cols);
                let close = (row.saturating_sub(1)..(row + 2).min(rows)).any(|r| {
                    (col.saturating_sub(1)..(col + 2).min(self.cols))
                        .any(|c| hit[r * self.cols + c])
                });
                hit[i] = close;
                !close
            });
            if rest.len() == count {
                break;
            }
        }
        among.iter().copied().filter(|&i| hit[i]).collect()
    }

    /// Tiles in ascending order as few rectangles.
    fn areas(&self, tiles: &[usize]) -> Vec<Rect> {
        let mut rows: Vec<Rect> = Vec::new();
        for &i in tiles {
            let r = self.tile_rect(i);
            match rows.last_mut() {
                Some(last) if last.y == r.y && last.x + last.w == r.x => last.w += r.w,
                _ => rows.push(r),
            }
        }
        let mut out: Vec<Rect> = Vec::new();
        for r in rows {
            let above = |o: &&mut Rect| o.y + o.h == r.y && (o.x, o.w) == (r.x, r.w);
            match out.iter_mut().find(above) {
                Some(o) => o.h += r.h,
                None => out.push(r),
            }
        }
        out
    }

    /// Bytes to send what is dirty in tile `i` exactly, without the cache.
    fn cost(&self, i: usize) -> f64 {
        let tile = &self.tiles[i];
        match (tile.dirty, tile.kind) {
            (None, _) => 0.,
            (_, Kind::Flat(_)) => 8.,
            (_, Kind::Text { runs }) => 30. + runs as f64 * self.run_bytes,
            (Some(d), Kind::Photo) => (d.w * d.h) as f64 * self.photo_bytes,
        }
    }

    /// Bytes for the whole tile when it is not exact. Measured on pages of
    /// text and photos.
    fn rough_cost(&self, i: usize, quality: Quality) -> f64 {
        match (self.tiles[i].kind, quality) {
            (Kind::Text { runs }, Quality::Coarse) => 30. + runs as f64 * 0.09,
            (Kind::Text { runs }, _) => 80. + runs as f64 * 0.7,
            (_, Quality::Coarse) => 100.,
            _ => 240.,
        }
    }

    /// How good the scene can be on this line.
    fn plan(&mut self, at: Instant, speed: Option<f64>) {
        let Some(mut scene) = self.scene.filter(|s| s.since.is_some()) else {
            return;
        };
        let speed = speed.unwrap_or(UNMEASURED);
        let time = if scene.moving {
            EXACT_VIDEO
        } else {
            EXACT_TIME
        };
        let staged = |i: &usize| self.tiles[*i].staged;
        let mut left: Vec<usize> = (0..self.tiles.len()).filter(staged).collect();
        let exact = |left: &[usize]| left.iter().map(|&i| self.cost(i)).sum::<f64>();
        if exact(&left) > speed * time {
            let kept = |i: usize| self.kept.by_key.contains_key(&self.key(self.tile_rect(i)));
            left.retain(|&i| {
                self.cost(i) > self.rough_cost(i, Quality::Coarse) && !(self.large(i) && kept(i))
            });
        }
        let rough = |i: &usize| self.rough_cost(*i, Quality::Rough);
        // Never better than what is drawn already, or the end takes longest.
        let quality = if exact(&left) <= speed * time {
            Quality::Exact
        } else if left.iter().map(rough).sum::<f64>() <= speed * ROUGH_TIME {
            Quality::Rough
        } else {
            Quality::Coarse
        };
        scene.quality = scene.quality.min(quality);
        scene.frozen |= at.saturating_duration_since(scene.started) >= FOLLOW;
        if scene.frozen {
            self.later.resize(self.now.len(), 0);
            for i in (0..self.tiles.len()).filter(staged) {
                // Its later pixels are newer than these already.
                if !self.tiles[i].newer {
                    let r = self.tile_rect(i);
                    for y in r.y..r.y + r.h {
                        let row = y * self.width + r.x..y * self.width + r.x + r.w;
                        self.later[row.clone()].copy_from_slice(&self.now[row]);
                    }
                }
            }
        }
        self.scene = Some(scene);
    }

    /// This tile is drawn on the visible surface again.
    fn unstage(&mut self, i: usize) {
        let better = self.scene.is_some_and(|s| s.since.is_none());
        let r = self.tile_rect(i);
        let tile = &mut self.tiles[i];
        if !std::mem::take(&mut tile.staged) {
            return;
        }
        if better {
            tile.quality = tile.before;
            tile.dirty = None;
        }
        if std::mem::take(&mut tile.newer) {
            tile.touched = true;
            for y in r.y..r.y + r.h {
                let row = y * self.width + r.x..y * self.width + r.x + r.w;
                self.now[row.clone()].copy_from_slice(&self.later[row]);
            }
        }
    }

    fn end_scene(&mut self) {
        for i in 0..self.tiles.len() {
            self.unstage(i);
        }
        self.scene = None;
    }

    /// The scene, if it is complete.
    pub fn finish(&mut self) -> Option<Op> {
        let scene = self.scene?;
        let ready = scene.quiet || scene.frozen || scene.since.is_none();
        if !ready || self.tiles.iter().any(|t| t.staged && t.dirty.is_some()) {
            return None;
        }
        let staged: Vec<usize> = (0..self.tiles.len())
            .filter(|&i| self.tiles[i].staged)
            .collect();
        for &i in &staged {
            self.tiles[i].before = self.tiles[i].quality;
        }
        self.end_scene();
        if staged.is_empty() {
            return None;
        }
        let (mut gaps, mut rects) = (Vec::new(), self.areas(&staged));
        if rects.len() > 1 {
            // Clients paint one part after the other, and that can be seen.
            // What lies between them comes along, so that it is one part.
            let col = |i: &usize| i % self.cols;
            let left = staged.iter().map(col).min().unwrap_or(0);
            let right = staged.iter().map(col).max().unwrap_or(0);
            let (first, last) = (staged[0], staged[staged.len() - 1]);
            let all: Vec<usize> = (first / self.cols..=last / self.cols)
                .flat_map(|row| (left..=right).map(move |col| (row, col)))
                .map(|(row, col)| row * self.cols + col)
                .collect();
            let between: Vec<usize> = all
                .iter()
                .copied()
                .filter(|i| staged.binary_search(i).is_err())
                .collect();
            let known = |&i: &usize| self.tiles[i].quality != Quality::Unknown;
            let parts = self.areas(&between);
            if parts.len() <= GAPS && between.iter().all(known) {
                (gaps, rects) = (parts, self.areas(&all));
            }
        }
        Some(Op::Show {
            gaps,
            rects,
            since: scene.since,
        })
    }

    /// The next picture of the scene that `made` does not know.
    pub fn soon(&self, made: impl Fn(Rect, Quality) -> bool) -> Option<(Rect, Quality)> {
        self.queue.iter().rev().find_map(|&i| {
            let whole = self.tile_rect(i);
            self.tiles[i].dirty?;
            let quality = self.approximate(i)?;
            (!made(whole, quality)).then_some((whole, quality))
        })
    }

    pub fn changed(&self, r: Rect) -> Instant {
        self.tiles[r.y / TILE * self.cols + r.x / TILE].changed
    }

    /// Whether this place is drawn on the hidden surface now.
    pub fn hidden(&self, x: usize, y: usize) -> bool {
        self.tiles[y / TILE * self.cols + x / TILE].staged
    }

    fn over(&self, r: Rect) -> impl Iterator<Item = usize> + use<> {
        let cols = self.cols;
        (r.y / TILE..=(r.y + r.h - 1) / TILE).flat_map(move |row| {
            (r.x / TILE..=(r.x + r.w - 1) / TILE).map(move |col| row * cols + col)
        })
    }

    /// Vertical moves of large parts, found by comparing rows of 64 pixels.
    fn scrolled(&self, large: &[usize]) -> Vec<Op> {
        let (top, bottom) = large.iter().fold((usize::MAX, 0), |(t, b), &i| {
            let r = self.tile_rect(i);
            (t.min(r.y), b.max(r.y + r.h))
        });
        let mut bands: Vec<usize> = large.iter().map(|i| i % self.cols).collect();
        bands.sort_unstable();
        bands.dedup();
        // Hash 0 stands for a row of one colour, which can be anywhere.
        let hash = |from: &[u32], band: usize, y: usize| {
            let start = y * self.width + band * TILE;
            let row = &from[start..(start + TILE).min((y + 1) * self.width)];
            if row.iter().all(|p| *p == row[0]) {
                return 0u64;
            }
            row.iter().fold(1u64, |h, p| {
                (h.rotate_left(5) ^ u64::from(*p)).wrapping_mul(0x517c_c1b7_2722_0a95)
            })
        };
        let mut votes: HashMap<isize, usize> = HashMap::new();
        let mut hashes = Vec::new();
        for &band in &bands {
            let old: Vec<u64> = (top..bottom).map(|y| hash(&self.client, band, y)).collect();
            let new: Vec<u64> = (top..bottom).map(|y| hash(&self.now, band, y)).collect();
            let mut places: HashMap<u64, Option<usize>> = HashMap::new();
            for (y, h) in old.iter().enumerate().filter(|(_, h)| **h != 0) {
                places
                    .entry(*h)
                    .and_modify(|p| *p = None)
                    .or_insert(Some(y));
            }
            for (y, h) in new.iter().enumerate().filter(|(y, h)| **h != old[*y]) {
                if let Some(Some(from)) = places.get(h) {
                    *votes.entry(*from as isize - y as isize).or_default() += 1;
                }
            }
            hashes.push((old, new));
        }
        let Some((&shift, &count)) = votes.iter().max_by_key(|(d, n)| (**n, -d.abs())) else {
            return Vec::new();
        };
        if count < 24 {
            return Vec::new();
        }
        let height = (bottom - top) as isize;
        // The longest stretch of each band that moved by that much.
        let stretch = |(old, new): &(Vec<u64>, Vec<u64>)| {
            let (mut best, mut start, mut real) = ((0, 0), 0, 0);
            for y in 0..=height {
                let from = y + shift;
                let same = y < height
                    && (0..height).contains(&from)
                    && new[y as usize] == old[from as usize];
                if same {
                    real += usize::from(new[y as usize] != 0);
                    continue;
                }
                if real >= 8 && y - start > best.1 - best.0 {
                    best = (start, y);
                }
                (start, real) = (y + 1, 0);
            }
            best
        };
        let mut found: Vec<(usize, usize, isize, isize)> = Vec::new();
        for (&band, hashes) in bands.iter().zip(&hashes) {
            let (from, to) = stretch(hashes);
            if to - from < 32 {
                continue;
            }
            if let Some((_, last, y0, y1)) = found.last_mut() {
                let common = (from.max(*y0), to.min(*y1));
                if *last + 1 == band && (common.1 - common.0) * 4 >= (to - from).max(*y1 - *y0) * 3
                {
                    (*last, *y0, *y1) = (band, common.0, common.1);
                    continue;
                }
            }
            found.push((band, band, from, to));
        }
        let mut edge = 0;
        found
            .into_iter()
            .map(|(first, last, y0, y1)| {
                let y = (top as isize + y0) as usize;
                let h = (y1 - y0) as usize;
                let source = (y as isize + shift) as usize;
                // The window rarely ends where a band does.
                let same = |x: usize| {
                    (0..h).all(|row| {
                        self.now[(y + row) * self.width + x]
                            == self.client[(source + row) * self.width + x]
                    })
                };
                let mut left = first * TILE;
                while left > edge && same(left - 1) {
                    left -= 1;
                }
                let mut right = ((last + 1) * TILE).min(self.width);
                while right < self.width && same(right) {
                    right += 1;
                }
                edge = right;
                Op::Copy {
                    from: Rect {
                        x: left,
                        y: source,
                        w: right - left,
                        h,
                    },
                    x: left,
                    y,
                }
            })
            .collect()
    }

    /// Repeat a copy on our picture of the client. Returns the tiles it hit.
    fn moved(&mut self, copy: &Op) -> Vec<usize> {
        let Op::Copy { from, x, y } = *copy else {
            return Vec::new();
        };
        let worst = |canvas: &Self, r: Rect| {
            canvas
                .over(r)
                .map(|i| canvas.tiles[i].quality)
                .min()
                .unwrap_or(Quality::Unknown)
        };
        let target = Rect { x, y, ..from };
        let hit: Vec<usize> = self.over(target).collect();
        let qualities: Vec<Quality> = hit
            .iter()
            .map(|&i| {
                let r = self.tile_rect(i);
                let (top, bottom) = (r.y.max(y), (r.y + r.h).min(y + from.h));
                let source = Rect {
                    x: r.x.max(x),
                    y: top - y + from.y,
                    w: (r.x + r.w).min(x + from.w) - r.x.max(x),
                    h: bottom - top,
                };
                // What is left of the old tile counts as well.
                if source.w * source.h == r.w * r.h {
                    worst(self, source)
                } else {
                    self.tiles[i].quality.min(worst(self, source))
                }
            })
            .collect();
        let row = |k: usize| if from.y < y { from.h - 1 - k } else { k };
        for k in (0..from.h).map(row) {
            let start = (from.y + k) * self.width + from.x;
            self.client
                .copy_within(start..start + from.w, (y + k) * self.width + x);
        }
        for (&i, quality) in hit.iter().zip(qualities) {
            let whole = self.tile_rect(i);
            self.tiles[i].quality = quality;
            self.tiles[i].kept = false;
            self.tiles[i].dirty = if quality == Quality::Unknown {
                Some(whole)
            } else {
                self.differing(whole)
            };
        }
        hit
    }

    /// Something changed that the client does not have yet.
    pub fn waiting(&self) -> bool {
        self.queue
            .iter()
            .any(|&i| self.tiles[i].dirty.is_some() && !self.improving(i))
    }

    /// Only a better picture of what the client shows already.
    fn improving(&self, i: usize) -> bool {
        self.tiles[i].staged && self.scene.is_some_and(|s| s.since.is_none())
    }

    /// The client will show these pixels.
    fn commit(&mut self, r: Rect) {
        for y in r.y..r.y + r.h {
            let at = y * self.width + r.x..y * self.width + r.x + r.w;
            self.client[at.clone()].copy_from_slice(&self.now[at]);
        }
    }

    /// `part` of tile `i` is exact now.
    fn exact(&mut self, i: usize, part: Rect) {
        self.commit(part);
        if part == self.tile_rect(i) {
            self.tiles[i].quality = Quality::Exact;
        }
        self.tiles[i].dirty = None;
    }

    /// The most useful piece of work. `speed` is in bytes per second; `spare`
    /// allows work that only improves what is already there.
    pub fn next(&mut self, at: Instant, speed: Option<f64>, spare: bool) -> Next {
        if let Some(scene) = &mut self.scene
            && scene.since.is_some()
            && scene.quality > Quality::Coarse
            && at.saturating_duration_since(scene.started) > LATE
        {
            scene.quality = Quality::Coarse;
        }
        if let Some(show) = self.finish() {
            return Next::Op(show);
        }
        while let Some(i) = self.queue.pop() {
            if let Some(dirty) = self.tiles[i].dirty {
                if !spare && self.improving(i) {
                    self.queue.push(i);
                    break;
                }
                self.turn += 1;
                self.tiles[i].turn = self.turn;
                return Next::Op(self.send(i, dirty, speed));
            }
        }
        // What the user does comes before a video, better pictures after it.
        let film = match self.shoot(at, speed) {
            Ok(op) => return Next::Op(op),
            Err(wait) => wait,
        };
        if !spare {
            return Next::Nothing;
        }
        let next = if self.scene.is_some_and(|s| s.since.is_some()) {
            Next::Later(LOOK)
        } else {
            self.improve(at, speed)
        };
        match (next, film) {
            (Next::Later(a), Some(b)) => Next::Later(a.min(b)),
            (Next::Nothing, Some(b)) => Next::Later(b),
            (next, _) => next,
        }
    }

    fn paste(&mut self, i: usize, whole: Rect) -> Option<Op> {
        let slot = self.kept.find(self.key(whole))?;
        self.exact(i, whole);
        self.tiles[i].kept = true;
        Some(Op::Paste {
            slot,
            x: whole.x,
            y: whole.y,
        })
    }

    fn send(&mut self, i: usize, dirty: Rect, speed: Option<f64>) -> Op {
        let whole = self.tile_rect(i);
        let kind = self.tiles[i].kind;
        if let Kind::Flat(color) = kind {
            return self.fill(i, dirty, color);
        }
        if dirty.w * dirty.h * 4 > whole.w * whole.h
            && let Some(op) = self.paste(i, whole)
        {
            return op;
        }
        if let Some(quality) = self.approximate(i) {
            if dirty != whole {
                self.tiles[i].kind = self.look(whole);
            }
            self.commit(whole);
            self.tiles[i].dirty = None;
            self.tiles[i].quality = quality;
            return Op::Photo {
                rect: whole,
                quality,
            };
        }
        match kind {
            Kind::Photo if self.tiles[i].staged => {
                self.exact(i, dirty);
                Op::Exact(dirty)
            }
            Kind::Photo => {
                let photos = 1 + self
                    .queue
                    .iter()
                    .filter(|&&q| self.tiles[q].kind == Kind::Photo)
                    .count();
                let bytes = (photos * TILE * TILE) as f64 * self.photo_bytes;
                let calm = self.tiles[i].heat < 3.;
                if !self.rough || calm && speed.is_some_and(|s| bytes < s * INSTANT) {
                    self.exact(i, dirty);
                    return Op::Exact(dirty);
                }
                self.commit(whole);
                self.tiles[i].dirty = None;
                self.tiles[i].quality = Quality::Rough;
                Op::Photo {
                    rect: whole,
                    quality: Quality::Rough,
                }
            }
            _ => self.text(i, dirty),
        }
    }

    /// The quality of a tile of the scene that is not sent exactly.
    fn approximate(&self, i: usize) -> Option<Quality> {
        let tile = &self.tiles[i];
        let scene = self.scene.filter(|_| tile.staged)?;
        match scene.quality {
            Quality::Exact => return None,
            Quality::Fine if tile.kind != Kind::Photo => return None,
            _ => {}
        }
        (self.cost(i) > self.rough_cost(i, scene.quality)).then_some(scene.quality)
    }

    fn fill(&mut self, i: usize, dirty: Rect, color: u32) -> Op {
        let mut rects = vec![dirty];
        self.exact(i, dirty);
        for k in (0..self.queue.len()).rev() {
            let q = self.queue[k];
            if self.tiles[q].kind != Kind::Flat(color)
                || self.tiles[q].staged != self.tiles[i].staged
            {
                continue;
            }
            let Some(r) = self.tiles[q].dirty else {
                continue;
            };
            self.exact(q, r);
            if let Some(last) = rects.last_mut()
                && last.x + last.w == r.x
                && (last.y, last.h) == (r.y, r.h)
            {
                last.w += r.w;
            } else {
                rects.push(r);
            }
            if rects.len() == 1000 {
                break;
            }
        }
        // Tiles done here stay in the queue without a dirty part.
        Op::Fill { color, rects }
    }

    /// Neighbours on the same line of text travel together.
    fn text(&mut self, i: usize, dirty: Rect) -> Op {
        let mut all = dirty;
        let mut parts = vec![(i, dirty)];
        let Kind::Text { mut runs } = self.tiles[i].kind else {
            unreachable!("only text is sent as text")
        };
        for q in i + 1..(i / self.cols + 1) * self.cols {
            let (Some(r), Kind::Text { runs: more }) = (self.tiles[q].dirty, self.tiles[q].kind)
            else {
                break;
            };
            if self.tiles[q].staged != self.tiles[i].staged || self.approximate(q).is_some() {
                break;
            }
            let (y, end) = (all.y.min(r.y), (all.y + all.h).max(r.y + r.h));
            let joined = Rect {
                x: all.x,
                y,
                w: r.x + r.w - all.x,
                h: end - y,
            };
            // Stay below the 64 KB that one compressed piece can hold.
            if joined.w * joined.h > (all.w * all.h + r.w * r.h) * 3 / 2 || runs + more > 12_000 {
                break;
            }
            // Drawing a kept tile is cheaper still.
            let whole = self.tile_rect(q);
            if r.w * r.h * 4 > whole.w * whole.h && self.kept.by_key.contains_key(&self.key(whole))
            {
                break;
            }
            runs += more;
            all = joined;
            parts.push((q, r));
        }
        for (q, r) in parts {
            self.exact(q, r);
        }
        self.commit(all);
        Op::Text(all)
    }

    /// Start on the next band of text, or of pictures when all text is sharp.
    /// Otherwise the time until there is one.
    fn sharpen(
        &mut self,
        at: Instant,
        speed: Option<f64>,
        quick: bool,
    ) -> Result<(), Option<Duration>> {
        let speed = speed.unwrap_or(UNMEASURED);
        let mut soonest: Option<Duration> = None;
        // Better pictures are only worth it if the exact ones take a while.
        for &photos in &[false, true][..2 - usize::from(quick)] {
            let mut band = Vec::new();
            for i in 0..self.tiles.len() {
                let tile = self.tiles[i];
                let goal = if photos {
                    Quality::Fine
                } else {
                    Quality::Exact
                };
                if (tile.kind == Kind::Photo) != photos
                    || tile.quality >= goal
                    || tile.quality == Quality::Unknown
                    || tile.dirty.is_some()
                    || tile.touched
                {
                    continue;
                }
                let quiet = at.saturating_duration_since(tile.changed);
                let need = if photos { REFINE[0] } else { SHARPEN };
                if quiet < need {
                    let wait = need - quiet;
                    soonest = Some(soonest.map_or(wait, |s| s.min(wait)));
                    continue;
                }
                band.push(i);
            }
            band.sort_by_key(|&i| self.away(i));
            let (mut bytes, mut part) = (0., 0);
            for (n, &i) in band.iter().enumerate() {
                let whole = self.tile_rect(i);
                self.tiles[i].kind = self.look(whole);
                self.tiles[i].dirty = Some(whole);
                bytes += if photos { 700. } else { self.cost(i) };
                self.tiles[i].dirty = None;
                if bytes <= speed * PART {
                    part = n + 1;
                }
                if bytes > speed * AT_ONCE {
                    band.truncate(part.max(1));
                    break;
                }
            }
            if !band.is_empty() {
                for &i in &band {
                    self.tiles[i].dirty = Some(self.tile_rect(i));
                    self.tiles[i].before = self.tiles[i].quality;
                    self.tiles[i].staged = true;
                }
                band.sort_by(|a, b| b.cmp(a));
                self.queue = band;
                self.scene = Some(Scene {
                    started: at,
                    since: None,
                    frozen: false,
                    moving: false,
                    quiet: true,
                    quality: Quality::Fine,
                });
                return Ok(());
            }
        }
        Err(soonest)
    }

    /// Tiles between this one and the pointer, or the top without one.
    fn away(&self, i: usize) -> usize {
        let (row, col) = (i / self.cols, i % self.cols);
        self.focus.map_or(row, |(x, y)| {
            row.abs_diff(y / TILE).max(col.abs_diff(x / TILE))
        })
    }

    /// Seconds until everything shown is exact, if nothing else happens.
    fn rest(&self, speed: Option<f64>) -> f64 {
        let bytes = |(i, tile): (usize, &Tile)| match (tile.quality, tile.kind) {
            (Quality::Exact | Quality::Unknown, _) => 0.,
            (_, Kind::Flat(_)) => 8.,
            (_, Kind::Text { runs }) => 30. + runs as f64 * self.run_bytes,
            (_, Kind::Photo) => {
                let r = self.tile_rect(i);
                (r.w * r.h) as f64 * self.photo_bytes
            }
        };
        self.tiles.iter().enumerate().map(bytes).sum::<f64>() / speed.unwrap_or(UNMEASURED)
    }

    fn improve(&mut self, at: Instant, speed: Option<f64>) -> Next {
        let count = self.tiles.len();
        let mut soonest: Option<Duration> = None;
        let quick = self.rest(speed) <= SOON;
        if self.stages {
            match self.sharpen(at, speed, quick) {
                Ok(()) => return self.next(at, speed, true),
                Err(wait) => soonest = wait,
            }
        }
        let first = usize::from(self.stages || quick);
        for &goal in &[Quality::Fine, Quality::Exact][first..] {
            for k in 0..count {
                let i = (self.sweep + k) % count;
                let tile = self.tiles[i];
                if tile.quality >= goal || tile.quality == Quality::Unknown || tile.touched {
                    continue;
                }
                // The last bit of a photo is most of its bytes, and can hardly
                // be seen. A thin line has better things to do, or costs money.
                if self.far
                    && !quick
                    && goal == Quality::Exact
                    && (tile.kind, tile.quality) == (Kind::Photo, Quality::Fine)
                    && speed.is_some_and(|s| s < THIN)
                {
                    continue;
                }
                let quiet = at.saturating_duration_since(tile.changed);
                let need = if quick {
                    // Between two steps of scrolling it would be for nothing.
                    SHARPEN.mul_f32(tile.heat.clamp(1., 4.))
                } else {
                    REFINE[usize::from(goal == Quality::Exact)]
                };
                if quiet < need {
                    let wait = need - quiet;
                    soonest = Some(soonest.map_or(wait, |s| s.min(wait)));
                    continue;
                }
                self.sweep = i;
                let whole = self.tile_rect(i);
                if let Some(op) = self.paste(i, whole) {
                    return Next::Op(op);
                }
                let kind = self.look(whole);
                self.tiles[i].kind = kind;
                if kind == Kind::Photo && goal == Quality::Fine {
                    self.tiles[i].quality = Quality::Fine;
                    return Next::Op(Op::Photo {
                        rect: whole,
                        quality: Quality::Fine,
                    });
                }
                self.exact(i, whole);
                return Next::Op(match kind {
                    Kind::Flat(color) => Op::Fill {
                        color,
                        rects: vec![whole],
                    },
                    Kind::Text { .. } => Op::Text(whole),
                    Kind::Photo => Op::Exact(whole),
                });
            }
        }
        for i in 0..count {
            let tile = self.tiles[i];
            if tile.kept || tile.quality != Quality::Exact || tile.touched {
                continue;
            }
            let quiet = at.saturating_duration_since(tile.changed);
            if quiet < KEEP {
                let wait = KEEP - quiet;
                soonest = Some(soonest.map_or(wait, |s| s.min(wait)));
                continue;
            }
            self.tiles[i].kept = true;
            let rect = self.tile_rect(i);
            let dear = match self.look(rect) {
                Kind::Flat(_) => false,
                Kind::Text { runs } => runs > WORTH_KEEPING,
                Kind::Photo => true,
            };
            if !dear {
                continue;
            }
            let key = self.key(rect);
            if self.kept.find(key).is_none()
                && let Some(slot) = self.kept.place(key)
            {
                return Next::Op(Op::Keep { slot, key, rect });
            }
        }
        soonest.map_or(Next::Nothing, Next::Later)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Does what a client does with the commands.
    struct Client {
        screen: Vec<u32>,
        hidden: Vec<u32>,
        width: usize,
        cache: HashMap<u16, (u64, usize, Vec<u32>)>,
        log: Vec<&'static str>,
    }

    impl Client {
        fn new(width: usize, height: usize) -> Self {
            Self {
                screen: vec![0; width * height],
                hidden: vec![0; width * height],
                width,
                cache: HashMap::new(),
                log: Vec::new(),
            }
        }
        fn grab(&self, r: Rect) -> Vec<u32> {
            (0..r.w * r.h)
                .map(|i| self.screen[(r.y + i / r.w) * self.width + r.x + i % r.w])
                .collect()
        }
        fn put(&mut self, r: Rect, pixels: &[u32]) {
            for (i, p) in pixels.iter().enumerate() {
                self.screen[(r.y + i / r.w) * self.width + r.x + i % r.w] = *p;
            }
        }
        fn apply(&mut self, canvas: &Canvas, op: Op) {
            if let Op::Show { gaps, .. } = &op
                && !gaps.is_empty()
            {
                self.apply(canvas, Op::Stage(gaps.clone()));
            }
            if let Op::Stage(rects) | Op::Show { rects, .. } = &op {
                let show = matches!(op, Op::Show { .. });
                assert!(!show || rects.len() == 1, "{rects:?}");
                for &r in rects {
                    if show {
                        std::mem::swap(&mut self.screen, &mut self.hidden);
                    }
                    let pixels = self.grab(r);
                    std::mem::swap(&mut self.screen, &mut self.hidden);
                    self.put(r, &pixels);
                    if !show {
                        std::mem::swap(&mut self.screen, &mut self.hidden);
                    }
                }
                self.log.push(if show { "show" } else { "stage" });
                return;
            }
            let place = match &op {
                Op::Fill { rects, .. } => (rects[0].x, rects[0].y),
                Op::Copy { x, y, .. } | Op::Paste { x, y, .. } => (*x, *y),
                Op::Text(r) | Op::Exact(r) => (r.x, r.y),
                Op::Keep { rect, .. } | Op::Photo { rect, .. } => (rect.x, rect.y),
                Op::Film { area, .. } => (area.x, area.y),
                Op::Stage(_) | Op::Show { .. } => unreachable!(),
            };
            let film = matches!(op, Op::Film { .. });
            let hidden = !film && canvas.hidden(place.0, place.1);
            if hidden {
                std::mem::swap(&mut self.screen, &mut self.hidden);
            }
            let used = match op {
                Op::Fill { color, rects } => {
                    for r in rects {
                        self.put(r, &vec![color; r.w * r.h]);
                    }
                    "fill"
                }
                Op::Copy { from, x, y } => {
                    let pixels = self.grab(from);
                    self.put(Rect { x, y, ..from }, &pixels);
                    "copy"
                }
                Op::Paste { slot, x, y } => {
                    let (_, w, pixels) = self.cache[&slot].clone();
                    let h = pixels.len() / w;
                    self.put(Rect { x, y, w, h }, &pixels);
                    "paste"
                }
                Op::Keep { slot, key, rect } => {
                    self.cache.insert(slot, (key, rect.w, self.grab(rect)));
                    "keep"
                }
                Op::Text(r) => {
                    self.put(r, &canvas.pixels(r));
                    "text"
                }
                Op::Exact(r) => {
                    self.put(r, &canvas.pixels(r));
                    "exact"
                }
                Op::Photo { rect, quality } => {
                    // Close, but never right.
                    let fine = quality == Quality::Fine;
                    let off = if fine { 1 } else { ROUGH };
                    let pixels: Vec<u32> = canvas.pixels(rect).iter().map(|p| p ^ off).collect();
                    self.put(rect, &pixels);
                    if fine { "fine" } else { "rough" }
                }
                Op::Film { area, rects } => {
                    for r in rects {
                        assert!(r.x >= area.x && r.x + r.w <= area.x + area.w);
                        assert!(r.y >= area.y && r.y + r.h <= area.y + area.h);
                        let pixels: Vec<u32> = canvas.pixels(r).iter().map(|p| p ^ ROUGH).collect();
                        self.put(r, &pixels);
                    }
                    "film"
                }
                Op::Stage(_) | Op::Show { .. } => unreachable!(),
            };
            if hidden {
                std::mem::swap(&mut self.screen, &mut self.hidden);
            }
            self.log.push(used);
        }
    }

    const ROUGH: u32 = 0x0011_0305;

    struct Rig {
        canvas: Canvas,
        client: Client,
        at: Instant,
    }

    impl Rig {
        fn new(width: usize, height: usize, slots: usize) -> Self {
            Self {
                canvas: Canvas::new(width, height, slots),
                client: Client::new(width, height),
                at: Instant::now(),
            }
        }
        /// Show `desktop` and send what is urgent. Returns what was used.
        fn show(&mut self, desktop: &[u32], speed: f64) -> Vec<&'static str> {
            let (w, h) = (self.canvas.width, self.canvas.height);
            self.at += Duration::from_millis(16);
            let whole = Rect { x: 0, y: 0, w, h };
            self.canvas.update(whole, desktop, self.at);
            for op in self.canvas.settle(self.at, Some(speed)) {
                self.client.apply(&self.canvas, op);
            }
            self.work(speed, false);
            std::mem::take(&mut self.client.log)
        }
        fn work(&mut self, speed: f64, spare: bool) -> Next {
            loop {
                match self.canvas.next(self.at, Some(speed), spare) {
                    Next::Op(op) => self.client.apply(&self.canvas, op),
                    _ if self.canvas.scene.is_some_and(|s| s.since.is_some()) => {
                        self.at += LOOK;
                        for op in self.canvas.settle(self.at, Some(speed)) {
                            self.client.apply(&self.canvas, op);
                        }
                    }
                    other => return other,
                }
            }
        }
        /// Let time pass until there is nothing left to improve.
        fn idle(&mut self, speed: f64) -> Vec<&'static str> {
            self.rest_at(speed);
            // A thin line leaves photos a bit short of exact.
            if speed < THIN {
                self.rest_at(THIN);
            }
            assert!(self.client.screen == self.canvas.now, "The client differs");
            std::mem::take(&mut self.client.log)
        }

        fn rest_at(&mut self, speed: f64) {
            loop {
                // As in life: what waited for the end of a scene is next.
                for op in self.canvas.settle(self.at, Some(speed)) {
                    self.client.apply(&self.canvas, op);
                }
                let next = self.work(speed, true);
                if let Next::Later(time) = next {
                    assert!(time > Duration::ZERO);
                    self.at += time;
                } else if !self.canvas.tiles.iter().any(|t| t.touched) {
                    break;
                }
            }
        }
    }

    const W: usize = 700;
    const H: usize = 500;

    fn noise(seed: u32) -> impl FnMut() -> u32 {
        let mut x = seed | 1;
        move || {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x
        }
    }

    /// Lines of made-up letters on white, moved up by `scroll`.
    fn page(scroll: usize) -> Vec<u32> {
        let mut out = vec![0xffff_ffff; W * H];
        for y in 0..H {
            let line = (y + scroll) / 16;
            if (y + scroll) % 16 < 11 {
                for x in 8..W - 8 {
                    let mut r =
                        noise((line * 7919 + x / 9 * 31 + (y + scroll) % 16 * 131 + 7) as u32);
                    if (r() ^ r()) % 3 == 0 && x % 9 < 7 {
                        out[y * W + x] = 0xff20_2020;
                    }
                }
            }
        }
        out
    }

    fn photo(seed: u32) -> Vec<u32> {
        let mut r = noise(seed);
        (0..W * H).map(|_| r() | OPAQUE).collect()
    }

    const SLOW: f64 = 64_000.;

    #[test]
    fn cheapest_command_for_each_kind() {
        let mut rig = Rig::new(W, H, 100);
        assert_eq!(rig.show(&vec![0xff33_6699; W * H], SLOW), ["fill"]);
        let used = rig.show(&page(0), SLOW);
        assert!(
            used.iter().all(|u| ["text", "fill"].contains(u)),
            "{used:?}"
        );
        assert_eq!(rig.client.screen, page(0), "Text is exact at once");
        // One letter is one small command.
        let mut typed = page(0);
        typed[200 * W + 300] = 0xffff_0000;
        typed[201 * W + 301] = 0xffff_0000;
        assert_eq!(rig.show(&typed, SLOW), ["text"]);
        assert_eq!(rig.client.screen, typed);
        assert!(rig.show(&typed, SLOW).is_empty(), "Nothing changed");
    }

    #[test]
    fn a_thin_line_is_not_kept_busy_with_the_last_bit_of_a_photo() {
        // Larger than what comes at once anyway.
        const THREAD: f64 = 25_000.;
        let mut rig = Rig::new(W, H, 100);
        rig.canvas.far = true;
        rig.show(&photo(5), THREAD);
        rig.rest_at(THREAD);
        let used = &rig.client.log;
        assert!(
            used.contains(&"fine") && !used.contains(&"exact"),
            "{used:?}"
        );
        // Exact after all as soon as the line has room for it.
        assert!(rig.idle(4. * THIN).contains(&"exact"));
        // Text is exact there as well.
        rig.show(&page(0), THREAD);
        rig.rest_at(THREAD);
        assert_eq!(rig.client.screen, page(0));
    }

    #[test]
    fn photos_are_rough_then_exact() {
        let mut rig = Rig::new(W, H, 100);
        let used = rig.show(&photo(5), SLOW);
        assert!(
            used.contains(&"rough") && !used.contains(&"exact"),
            "{used:?}"
        );
        let used = rig.idle(SLOW);
        assert!(
            used.contains(&"fine") && used.contains(&"exact"),
            "{used:?}"
        );
        // On a fast line there is no reason to be rough.
        let used = rig.show(&photo(6), 1e9);
        assert!(!used.contains(&"rough"), "{used:?}");
        assert_eq!(rig.client.screen, photo(6));
        // A client without approximate pictures never gets one.
        rig.canvas.rough = false;
        assert!(!rig.show(&photo(7), SLOW).contains(&"rough"));
    }

    #[test]
    fn scrolling_moves_what_is_there() {
        let mut rig = Rig::new(W, H, 100);
        rig.show(&page(0), SLOW);
        for scroll in [48, 101, 60, 0] {
            let used = rig.show(&page(scroll), SLOW);
            assert!(used.contains(&"copy"), "{scroll}: {used:?}");
            assert!(used.len() < 24, "{scroll}: {used:?}");
            assert_eq!(rig.client.screen, page(scroll));
        }
    }

    #[test]
    fn known_tiles_come_from_the_cache() {
        let mut rig = Rig::new(W, H, 100);
        rig.show(&page(0), SLOW);
        assert!(rig.idle(SLOW).contains(&"keep"));
        rig.show(&vec![0xff00_0000; W * H], SLOW);
        let used = rig.show(&page(0), SLOW);
        assert!(
            used.iter().all(|u| ["paste", "text", "fill"].contains(u)),
            "{used:?}"
        );
        let pasted = used.iter().filter(|u| **u == "paste").count();
        assert!(pasted > 60, "{used:?}");
        assert_eq!(rig.client.screen, page(0));
        // Another connection of the same client, which kept its tiles.
        let mut next = Rig::new(W, H, 100);
        next.client.cache = std::mem::take(&mut rig.client.cache);
        let kept = next.client.cache.iter().map(|(slot, tile)| (tile.0, *slot));
        next.canvas.remember(kept.collect());
        assert!(next.show(&page(0), SLOW).contains(&"paste"));
        assert_eq!(next.client.screen, page(0));
    }

    #[test]
    fn a_small_cache_is_reused() {
        let mut rig = Rig::new(W, H, 5);
        for round in 0..4 {
            rig.show(&page(round * 1000), SLOW);
            rig.idle(SLOW);
            assert!(rig.client.cache.len() <= 5);
            assert!(rig.client.cache.keys().all(|slot| (1..=5).contains(slot)));
        }
    }

    /// The visible surface with one exact and one rough form for each pixel.
    fn is(screen: &[u32], desktop: &[u32]) -> bool {
        let same = |(a, b): (&u32, &u32)| a == b || *a == b ^ 1 || *a == b ^ ROUGH;
        screen.iter().zip(desktop).all(same)
    }

    #[test]
    fn a_large_change_is_shown_at_once() {
        for speed in [SLOW, 400_000., 1e9] {
            let mut rig = Rig::new(W, H, 100);
            rig.canvas.stages = true;
            let whole = Rect {
                x: 0,
                y: 0,
                w: W,
                h: H,
            };
            let blank = vec![0; W * H];
            let mut old = blank.clone();
            for new in [
                page(0),
                page(40),
                photo(5),
                page(900),
                vec![0xff33_6699; W * H],
            ] {
                rig.at += Duration::from_millis(500);
                rig.canvas.update(whole, &new, rig.at);
                for op in rig.canvas.settle(rig.at, Some(speed)) {
                    rig.client.apply(&rig.canvas, op);
                }
                let mut steps = 0;
                for look in [false, true] {
                    if look {
                        // It may have been half drawn, so one more look.
                        assert!(old == rig.client.screen, "Shown too early");
                        rig.at += LOOK;
                        assert!(rig.canvas.settle(rig.at, Some(speed)).is_empty());
                    }
                    while let Next::Op(op) = rig.canvas.next(rig.at, Some(speed), false) {
                        assert!(old == rig.client.screen, "Shown before it is complete");
                        rig.client.apply(&rig.canvas, op);
                        steps += 1;
                    }
                }
                assert!(steps > 1 && is(&rig.client.screen, &new), "{steps}");
                // Better pictures come in whole bands and never look worse.
                while let Next::Op(op) = rig.canvas.next(rig.at, Some(speed), true) {
                    rig.client.apply(&rig.canvas, op);
                    assert!(is(&rig.client.screen, &new));
                }
                rig.idle(speed);
                old = new;
            }
        }
    }

    /// The screen after each step in which it gets better.
    fn steps(rig: &mut Rig, speed: f64) -> Vec<Vec<u32>> {
        let mut out = Vec::new();
        loop {
            match rig.canvas.next(rig.at, Some(speed), true) {
                Next::Op(op) => {
                    rig.client.apply(&rig.canvas, op);
                    if rig.client.log.pop() == Some("show") {
                        out.push(rig.client.screen.clone());
                    }
                }
                Next::Later(time) if time < Duration::from_secs(1) => rig.at += time,
                _ => return out,
            }
        }
    }

    #[test]
    fn a_blurry_page_gets_sharp_in_few_steps_and_first_at_the_pointer() {
        let blurry = |speed| {
            let mut rig = Rig::new(W, H, 100);
            rig.canvas.stages = true;
            rig.canvas.focus = Some((600, 400));
            rig.show(&page(0), speed);
            assert!(rig.client.screen != page(0), "Already sharp");
            rig
        };
        let all = page(0);
        // Seconds for the whole page: about one, and many.
        let total = blurry(SLOW).canvas.rest(Some(1.));
        let quick = steps(&mut blurry(total), total);
        assert_eq!(quick.len(), 1, "All in one step");
        assert_eq!(quick[0], all);
        let slow = steps(&mut blurry(total / 8.), total / 8.);
        assert!((5..=16).contains(&slow.len()), "{} steps", slow.len());
        let (here, far) = (400 * W + 576..400 * W + 640, 0..64);
        assert_eq!(slow[0][here.clone()], all[here]);
        let row = |screen: &[u32]| {
            (0..64).all(|y| screen[y * W..][far.clone()] == all[y * W..][far.clone()])
        };
        assert!(!row(&slow[0]) && row(slow.last().unwrap()));
        assert_eq!(slow.last().unwrap(), &all);
    }

    #[test]
    fn typing_goes_on_while_a_scene_loads() {
        let mut rig = Rig::new(W, H, 100);
        rig.canvas.stages = true;
        let mut desktop = page(0);
        rig.show(&desktop, SLOW);
        rig.idle(SLOW);
        let whole = Rect {
            x: 0,
            y: 0,
            w: W,
            h: H,
        };
        // The upper part changes, and again before that is complete.
        for seed in [5, 6] {
            desktop[..W * 256].copy_from_slice(&photo(seed)[..W * 256]);
            rig.at += Duration::from_millis(120);
            rig.canvas.update(whole, &desktop, rig.at);
            for op in rig.canvas.settle(rig.at, Some(SLOW)) {
                rig.client.apply(&rig.canvas, op);
            }
            let Next::Op(op) = rig.canvas.next(rig.at, Some(SLOW), false) else {
                panic!("Nothing to do");
            };
            rig.client.apply(&rig.canvas, op);
        }
        // A letter far below is the next thing sent.
        let place = 480 * W + 300;
        desktop[place] = 0xffff_0000;
        rig.at += Duration::from_millis(16);
        rig.canvas.update(whole, &desktop, rig.at);
        assert!(rig.canvas.settle(rig.at, Some(SLOW)).is_empty());
        let Next::Op(op) = rig.canvas.next(rig.at, Some(SLOW), false) else {
            panic!("Nothing to do");
        };
        rig.client.apply(&rig.canvas, op);
        assert_eq!(rig.client.screen[place], 0xffff_0000);
        assert!(is(&rig.client.screen[..W * 256], &page(0)[..W * 256]));
        // More changes above cannot delay the first complete picture.
        for seed in 7.. {
            desktop[..W * 256].copy_from_slice(&photo(seed)[..W * 256]);
            rig.at += Duration::from_millis(16);
            rig.canvas.update(whole, &desktop, rig.at);
            for op in rig.canvas.settle(rig.at, Some(SLOW)) {
                rig.client.apply(&rig.canvas, op);
            }
            for _ in 0..4 {
                if let Next::Op(op) = rig.canvas.next(rig.at, Some(SLOW), false) {
                    rig.client.apply(&rig.canvas, op);
                }
            }
            if rig.client.log.contains(&"show") {
                break;
            }
            assert!(seed < 30, "The picture never comes");
        }
        assert!(is(&rig.client.screen[..W * 256], &photo(6)[..W * 256]));
        rig.idle(SLOW);
    }

    /// Its tiles are sent only as video, and nothing else is.
    #[test]
    fn a_video_gets_its_own_way() {
        let mut rig = Rig::new(W, H, 100);
        (rig.canvas.stages, rig.canvas.films) = (true, true);
        let mut desktop = page(0);
        rig.show(&desktop, SLOW);
        rig.idle(SLOW);
        // Not at the edges of tiles, and with a letter typed in between.
        let play = |rig: &mut Rig, desktop: &mut Vec<u32>, frames: std::ops::Range<u32>| {
            let mut used = Vec::new();
            for seed in frames {
                let picture = photo(seed * 2);
                for y in 40..300 {
                    let row = y * W + 100..y * W + 420;
                    desktop[row.clone()].copy_from_slice(&picture[row]);
                }
                rig.at += Duration::from_millis(24);
                used.extend(rig.show(desktop, SLOW));
            }
            used
        };
        assert!(
            !play(&mut rig, &mut desktop, 10..15).contains(&"film"),
            "too early"
        );
        play(&mut rig, &mut desktop, 15..60);
        let used = play(&mut rig, &mut desktop, 60..70);
        assert!(used.iter().all(|u| *u == "film"), "{used:?}");
        assert!(used.len() >= 9);
        desktop[480 * W + 300] = 0xffff_0000;
        let used = play(&mut rig, &mut desktop, 70..71);
        assert_eq!(used, ["fill", "film"]);
        rig.idle(SLOW);
        assert!(is(&rig.client.screen, &desktop));
        // A new page over everything ends it at once.
        play(&mut rig, &mut desktop, 71..73);
        assert!(!rig.show(&photo(1), SLOW).contains(&"film"));
        rig.idle(SLOW);

        // What only moves is no video.
        let long: Vec<u32> = [page(3), page(4), page(5)].concat();
        let mut used = Vec::new();
        for step in 0..60 {
            rig.at += Duration::from_millis(24);
            used.extend(rig.show(&long[step * 16 * W..][..W * H], SLOW));
        }
        assert!(!used.contains(&"film"), "{used:?}");
    }

    /// Whatever happens, in the end the client shows the desktop.
    #[test]
    fn any_mix_settles_exactly() {
        for stages in [false, true] {
            for films in [false, true] {
                mix(stages, films);
            }
        }
    }

    fn mix(stages: bool, films: bool) {
        let mut random = noise(99);
        let mut rig = Rig::new(W, H, 40);
        (rig.canvas.stages, rig.canvas.films) = (stages, films);
        let (mut desktop, mut seen) = (page(0), false);
        for step in 0..120 {
            seen |= rig.canvas.film.is_some();
            let n = |max: usize, r: u32| r as usize % max;
            let (x, y) = (n(W - 20, random()), n(H - 20, random()));
            let (w, h) = (1 + n(W - x, random()), 1 + n(H - y, random()));
            let picture = match random() % 4 {
                0 => vec![random() | OPAQUE; W * H],
                1 => page(n(300, random())),
                2 => photo(random()),
                _ => desktop
                    .iter()
                    .copied()
                    .skip(W * 30)
                    .chain(photo(3))
                    .take(W * H)
                    .collect(),
            };
            for row in y..y + h {
                desktop[row * W + x..row * W + x + w]
                    .copy_from_slice(&picture[row * W + x..row * W + x + w]);
            }
            if step % 4 == 1 {
                // Not everything gets out before the next change.
                rig.at += Duration::from_millis(16);
                let whole = Rect {
                    x: 0,
                    y: 0,
                    w: W,
                    h: H,
                };
                rig.canvas.update(whole, &desktop, rig.at);
                for op in rig.canvas.settle(rig.at, Some(SLOW)) {
                    rig.client.apply(&rig.canvas, op);
                }
                for _ in 0..n(60, random()) {
                    if let Next::Op(op) = rig.canvas.next(rig.at, Some(SLOW), step % 8 == 1) {
                        rig.client.apply(&rig.canvas, op);
                    }
                }
                continue;
            }
            rig.show(&desktop, if step % 3 == 0 { 1e9 } else { SLOW });
            if films && step % 40 < 30 {
                rig.at += Duration::from_millis(40);
            } else if step % 10 == 9 {
                rig.idle(SLOW);
            }
            if step == 60 {
                rig.client.screen.fill(7);
                rig.canvas.forget();
            }
        }
        rig.idle(SLOW);
        assert_eq!(seen, films);
        rig.canvas.resized(300, 200);
        rig.client = Client {
            cache: std::mem::take(&mut rig.client.cache),
            ..Client::new(300, 200)
        };
        rig.show(&vec![0xff12_3456; 300 * 200], SLOW);
        rig.idle(SLOW);
    }
}
