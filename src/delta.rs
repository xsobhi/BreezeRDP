//! Only commit pixels to the reference when yielding them to the RDP encoder.
//! Replacing an unconsumed snapshot therefore cannot leave a permanent hole.
use ironrdp_server::{BitmapUpdate, PixelFormat};
use std::collections::VecDeque;
use std::sync::Arc;

const TILE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}

pub struct Damage {
    width: usize,
    height: usize,
    sent: Vec<u8>,
    known: Vec<bool>,
    newest: Arc<Vec<u8>>,
    pending: VecDeque<Rect>,
    start: usize,
}

impl Damage {
    pub fn new(width: u16, height: u16) -> Self {
        let (width, height) = (width as usize, height as usize);
        Self {
            width,
            height,
            sent: vec![0; width * height * 4],
            known: vec![false; width.div_ceil(TILE) * height.div_ceil(TILE)],
            newest: Arc::default(),
            pending: VecDeque::new(),
            start: 0,
        }
    }

    fn dirty(&self, x: usize, y: usize) -> bool {
        let index = y / TILE * self.width.div_ceil(TILE) + x / TILE;
        if !self.known[index] {
            return true;
        }
        let bytes = (self.width - x).min(TILE) * 4;
        (y..(y + TILE).min(self.height)).any(|row| {
            let first = (row * self.width + x) * 4;
            self.sent[first..first + bytes] != self.newest[first..first + bytes]
        })
    }

    pub fn reset(&mut self) {
        self.known.fill(false);
        self.start = 0;
        self.pending.clear();
    }
    pub fn replace(&mut self, frame: Arc<Vec<u8>>, max_tiles: usize) {
        assert_eq!(frame.len(), self.sent.len());
        self.newest = frame;
        self.pending.clear();
        // Sweep from the last delivered region. Even with continuous motion
        // and a saturated link the bottom of the screen must get a turn.
        let cols = self.width.div_ceil(TILE);
        let count = self.known.len();
        let mut scanned = 0;
        while scanned < count {
            let i = (self.start + scanned) % count;
            let (x, y) = (i % cols * TILE, i / cols * TILE);
            scanned += 1;
            if !self.dirty(x, y) {
                continue;
            }
            let mut end = x + TILE;
            while scanned < count
                && end < self.width
                && end - x < max_tiles * TILE
                && self.dirty(end, y)
            {
                end += TILE;
                scanned += 1;
            }
            self.pending.push_back(Rect {
                x,
                y,
                w: end.min(self.width) - x,
                h: TILE.min(self.height - y),
            });
        }
    }

    // A caret or short line of text can straddle two tiles. Trim their
    // unchanged margins in 4-pixel columns to keep bitmap widths RDP-aligned.
    // Unknown tiles must be transmitted in full, even if they are black.
    fn trim(&self, r: Rect) -> Rect {
        let mut left = r.w;
        let mut right = 0;
        let mut top = r.h;
        let mut bottom = 0;
        for row in 0..r.h {
            let from = ((r.y + row) * self.width + r.x) * 4;
            let to = from + r.w * 4;
            let old = &self.sent[from..to];
            let new = &self.newest[from..to];
            if old == new {
                continue;
            }
            top = top.min(row);
            bottom = row + 1;
            if left != 0 || right != r.w {
                let mut blocks = old.as_chunks::<16>().0.iter().zip(new.as_chunks::<16>().0);
                if let Some(first) = blocks.clone().position(|(a, b)| a != b) {
                    left = left.min(first * 4);
                }
                if let Some(last) = blocks.rposition(|(a, b)| a != b) {
                    right = right.max((last + 1) * 4);
                }
            }
        }
        if left >= right || top >= bottom {
            return r;
        }
        Rect {
            x: r.x + left,
            y: r.y + top,
            w: right - left,
            h: bottom - top,
        }
    }

    pub fn pop(&mut self) -> Option<BitmapUpdate> {
        let area = self.pending.pop_front()?;
        let first = area.y / TILE * self.width.div_ceil(TILE) + area.x / TILE;
        let end = first + area.w.div_ceil(TILE);
        let r = if self.known[first..end].iter().all(|sent| *sent) && area.w.is_multiple_of(4) {
            self.trim(area)
        } else {
            area
        };
        let mut data = Vec::with_capacity(r.w * r.h * 4);
        for y in r.y..r.y + r.h {
            let first = (y * self.width + r.x) * 4;
            let row = &self.newest[first..first + r.w * 4];
            self.sent[first..first + r.w * 4].copy_from_slice(row);
            data.extend_from_slice(row);
        }
        self.known[first..end].fill(true);
        self.start = end % self.known.len();
        Some(BitmapUpdate {
            x: r.x as u16,
            y: r.y as u16,
            width: (r.w as u16).try_into().unwrap(),
            height: (r.h as u16).try_into().unwrap(),
            format: PixelFormat::RgbA32,
            stride: (r.w * 4).try_into().unwrap(),
            data: data.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn idle_and_edge_damage() {
        let mut d = Damage::new(132, 75);
        let mut f = vec![0; 132 * 75 * 4];
        d.replace(Arc::new(f.clone()), 8);
        assert!(d.pop().is_some());
        assert!(d.pop().is_some());
        d.replace(Arc::new(f.clone()), 8);
        assert!(d.pop().is_none());
        *f.last_mut().unwrap() = 20;
        d.replace(Arc::new(f.clone()), 8);
        let b = d.pop().unwrap();
        assert_eq!((b.x, b.y, b.width.get(), b.height.get()), (128, 74, 4, 1));
        assert_eq!(b.data.last(), Some(&20));
        assert!(d.pop().is_none());
    }
    #[test]
    fn crop_crossing_tiles_and_refresh() {
        let mut d = Damage::new(192, 96);
        let mut f = vec![0; 192 * 96 * 4];
        d.replace(Arc::new(f.clone()), 8);
        while d.pop().is_some() {}
        for (x, y) in [(62, 1), (67, 59), (58, 45)] {
            f[(192 * y + x) * 4] = 123;
        }
        d.replace(Arc::new(f.clone()), 8);
        let b = d.pop().unwrap();
        assert_eq!((b.x, b.y, b.width.get(), b.height.get()), (56, 1, 12, 59));
        assert_eq!(d.sent, f);
        assert!(d.pop().is_none());
        d.reset();
        d.replace(Arc::new(f), 8);
        assert_eq!(d.pop().unwrap().width.get(), 192);
    }

    #[test]
    fn interrupted_edits_converge() {
        let mut d = Damage::new(268, 129);
        let mut f = vec![0; 268 * 129 * 4];
        let mut client = f.clone();
        let mut seed = 429u32;
        for tick in 0..90 {
            for _ in 0..19 {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let idx = seed as usize % f.len();
                f[idx] ^= 45;
            }
            d.replace(Arc::new(f.clone()), 1 + tick % 4);
            for _ in 0..if tick == 89 { 100 } else { 2 } {
                let Some(b) = d.pop() else {
                    break;
                };
                let stride = b.stride.get();
                assert_eq!(stride % 16, 0);
                for (i, pixels) in b.data.chunks(stride).enumerate() {
                    let offset = ((usize::from(b.y) + i) * 268 + usize::from(b.x)) * 4;
                    client[offset..offset + stride].copy_from_slice(pixels);
                }
            }
        }
        assert_eq!(client, f);
    }

    #[test]
    fn latest_snapshot_replaces_stale_regions_without_loss() {
        let mut d = Damage::new(192, 128);
        d.replace(Arc::new(vec![2; 192 * 128 * 4]), 1);
        d.pop();
        let f = Arc::new(vec![1; 192 * 128 * 4]);
        for _ in 0..6 {
            d.replace(f.clone(), 1);
            d.pop().unwrap();
        }
        assert_eq!(d.sent, *f);
        d.replace(f, 1);
        assert!(d.pop().is_none());
    }
}
