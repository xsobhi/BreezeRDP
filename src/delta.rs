//! Only commit pixels to the reference when yielding them to the RDP encoder.
//! Replacing an unconsumed snapshot therefore cannot leave a permanent hole.
use ironrdp_server::{BitmapUpdate, PixelFormat};
use std::collections::VecDeque;
use std::sync::Arc;

const TILE: usize = 64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Rect {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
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

    pub fn pop(&mut self) -> Option<BitmapUpdate> {
        let r = self.pending.pop_front()?;
        let mut data = Vec::with_capacity(r.w * r.h * 4);
        for y in r.y..r.y + r.h {
            let first = (y * self.width + r.x) * 4;
            let row = &self.newest[first..first + r.w * 4];
            self.sent[first..first + r.w * 4].copy_from_slice(row);
            data.extend_from_slice(row);
        }
        let first = r.y / TILE * self.width.div_ceil(TILE) + r.x / TILE;
        let end = first + r.w.div_ceil(TILE);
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
        assert_eq!((b.x, b.y, b.width.get(), b.height.get()), (128, 64, 4, 11));
        assert_eq!(b.data.last(), Some(&20));
        assert!(d.pop().is_none());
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
