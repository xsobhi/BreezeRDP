//! Pointer shapes the client has. It draws the pointer itself, so moving it
//! costs nothing and never waits for a picture.
use ironrdp_server::{DisplayUpdate, RGBAPointer};

#[derive(Clone, PartialEq)]
pub struct Cursor {
    pub width: u16,
    pub height: u16,
    pub hot: (u16, u16),
    /// Premultiplied ARGB, top row first.
    pub pixels: Vec<u32>,
}

pub struct Pointers {
    known: Vec<Cursor>,
    next: usize,
    slots: usize,
    largest: u16,
}

impl Pointers {
    pub fn new(slots: u16, largest: u16) -> Self {
        Self {
            known: Vec::new(),
            next: 0,
            slots: usize::from(slots).min(32),
            largest,
        }
    }

    pub fn show(&mut self, cursor: Cursor) -> DisplayUpdate {
        if cursor.pixels.iter().all(|p| p >> 24 == 0) {
            return DisplayUpdate::HidePointer;
        }
        if self.slots == 0 || cursor.width.max(cursor.height) > self.largest {
            return DisplayUpdate::DefaultPointer;
        }
        if let Some(index) = self.known.iter().position(|c| *c == cursor) {
            return DisplayUpdate::CachedPointer(index as u16);
        }
        let straight = |p: &u32| {
            let [b, g, r, a] = p.to_le_bytes();
            let full = |c: u8| (u32::from(c) * 255 / u32::from(a).max(1)).min(255) as u8;
            [full(b), full(g), full(r), a]
        };
        let rows = cursor.pixels.rchunks_exact(cursor.width.into());
        let pointer = RGBAPointer {
            cache_index: self.next as u16,
            width: cursor.width,
            height: cursor.height,
            hot_x: cursor.hot.0.min(cursor.width - 1),
            hot_y: cursor.hot.1.min(cursor.height - 1),
            data: rows.flatten().flat_map(straight).collect(),
        };
        if self.next < self.known.len() {
            self.known[self.next] = cursor;
        } else {
            self.known.push(cursor);
        }
        self.next = (self.next + 1) % self.slots;
        DisplayUpdate::RGBAPointer(pointer)
    }
}
