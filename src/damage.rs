//! Which parts of the desktop changed, and drawing only those into the window.
use crate::viewer::viewport;
use ironrdp_pdu::geometry::InclusiveRectangle;

/// More changes than this are drawn as one, so that a slow viewer never builds
/// up a long list of small ones.
const PARTS: usize = 16;

/// Left, top, right and bottom in window pixels, without the last two.
pub type Part = [usize; 4];

/// What changed since the last drawing.
#[derive(Default)]
pub struct Damage {
    areas: Vec<InclusiveRectangle>,
    /// Mix neighbors when the picture does not fit the window's pixels.
    pub smooth: bool,
}

fn union(a: &InclusiveRectangle, b: &InclusiveRectangle) -> InclusiveRectangle {
    InclusiveRectangle {
        left: a.left.min(b.left),
        top: a.top.min(b.top),
        right: a.right.max(b.right),
        bottom: a.bottom.max(b.bottom),
    }
}

fn pixels(r: &InclusiveRectangle) -> u64 {
    let side = |from: u16, to: u16| u64::from(to.saturating_sub(from)) + 1;
    side(r.left, r.right) * side(r.top, r.bottom)
}

// Two colors, `part` of 256 from the second one.
fn mix(a: u32, b: u32, part: u32) -> u32 {
    let of = |mask| ((a & mask) * (256 - part) + (b & mask) * part) >> 8 & mask;
    of(0xff00ff) | of(0xff00)
}

// The two pixels around the center of pixel `at` of `out`, and the part of the
// second one.
fn between(at: usize, out: usize, size: usize) -> (usize, usize, u32) {
    let position = ((2 * at + 1) * size * 128 / out).saturating_sub(128);
    let first = (position >> 8).min(size - 1);
    (first, (first + 1).min(size - 1), (position & 255) as u32)
}

impl Damage {
    pub fn add(&mut self, r: &InclusiveRectangle) {
        let mut new = r.clone();
        // Together with one that overlaps or touches it. The result may touch more.
        while let Some(i) = (self.areas.iter())
            .position(|old| pixels(&union(old, &new)) <= pixels(old) + pixels(&new))
        {
            new = union(&self.areas.swap_remove(i), &new);
        }
        if self.areas.len() == PARTS {
            new = self.areas.drain(..).fold(new, |all, old| union(&all, &old));
        }
        self.areas.push(new);
    }

    pub fn areas(&self) -> &[InclusiveRectangle] {
        &self.areas
    }

    /// Take over what the other one has.
    pub fn append(&mut self, other: &mut Self) {
        for area in other.areas.drain(..) {
            self.add(&area);
        }
    }

    pub fn full(&mut self) {
        self.areas = vec![InclusiveRectangle {
            left: 0,
            top: 0,
            right: u16::MAX,
            bottom: u16::MAX,
        }];
    }

    /// Draw it, and return where in the window.
    pub fn render(
        &mut self,
        src: &[u8],
        dst: &mut [u32],
        size: (usize, usize),
        window: (usize, usize),
    ) -> Vec<Part> {
        let areas = std::mem::take(&mut self.areas);
        let parts = areas
            .into_iter()
            .filter_map(|area| self.part(area, src, dst, size, window));
        parts.collect()
    }

    fn part(
        &self,
        mut r: InclusiveRectangle,
        src: &[u8],
        dst: &mut [u32],
        (width, height): (usize, usize),
        window: (usize, usize),
    ) -> Option<Part> {
        let (ox, oy, dw, dh) = viewport(window, (width, height));
        if self.smooth {
            // A pixel also shows up in its neighbors.
            let reach = 1 + width.div_ceil(dw) as u16;
            r.left = r.left.saturating_sub(reach);
            r.top = r.top.saturating_sub(reach);
            r.right = r.right.saturating_add(reach);
            r.bottom = r.bottom.saturating_add(reach);
        }
        let left = r.left as usize;
        let right = (r.right as usize + 1).min(width);
        if left >= right || r.top as usize >= height {
            return None;
        }
        let src = src.as_chunks::<4>().0;
        // Invert the nearest-neighbor sampling map to bound the output work.
        let x1 = (left * dw).div_ceil(width);
        let x2 = (right * dw).div_ceil(width);
        let y1 = (r.top as usize * dh).div_ceil(height);
        let y2 = (((r.bottom as usize + 1).min(height)) * dh).div_ceil(height);
        let part = [ox + x1, oy + y1, ox + x2, oy + y2];
        let rgb = |pixel: &[u8; 4]| u32::from_be_bytes([0, pixel[0], pixel[1], pixel[2]]);
        if self.smooth {
            // Rows are stretched once and kept for the next ones that need them.
            let columns: Vec<_> = (x1..x2).map(|x| between(x, dw, width)).collect();
            let mut rows = [
                (usize::MAX, vec![0; x2 - x1]),
                (usize::MAX, vec![0; x2 - x1]),
            ];
            for y in y1..y2 {
                let (first, second, part) = between(y, dh, height);
                for line in [first, second] {
                    let (known, row) = &mut rows[line & 1];
                    if *known != line {
                        *known = line;
                        let from = &src[line * width..][..width];
                        for (out, &(a, b, part)) in row.iter_mut().zip(&columns) {
                            *out = mix(rgb(&from[a]), rgb(&from[b]), part);
                        }
                    }
                }
                let to = (oy + y) * window.0 + ox;
                let (above, below) = (&rows[first & 1].1, &rows[second & 1].1);
                for ((out, a), b) in dst[to + x1..to + x2].iter_mut().zip(above).zip(below) {
                    *out = mix(*a, *b, part);
                }
            }
            return Some(part);
        }
        for y in y1..y2 {
            let from = (y * height / dh) * width;
            let to = (oy + y) * window.0 + ox;
            if dw == width {
                for (out, pixel) in dst[to + x1..to + x2]
                    .iter_mut()
                    .zip(&src[from + x1..from + x2])
                {
                    *out = rgb(pixel);
                }
            } else {
                for x in x1..x2 {
                    dst[to + x] = rgb(&src[from + x * width / dw]);
                }
            }
        }
        Some(part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::viewer::pointer;

    /// A blinking cursor and a clock far away from it stay two small drawings.
    #[test]
    fn distant_changes_stay_apart() {
        let at = |left, top| InclusiveRectangle {
            left,
            top,
            right: left + 9,
            bottom: top + 9,
        };
        let mut d = Damage::default();
        for r in [at(0, 0), at(900, 500), at(10, 0), at(5, 0), at(900, 500)] {
            d.add(&r);
        }
        assert_eq!(d.areas.len(), 2);
        let (src, mut dst) = (vec![1; 1000 * 600 * 4], vec![0; 1000 * 600]);
        let mut parts = d.render(&src, &mut dst, (1000, 600), (1000, 600));
        parts.sort();
        assert_eq!(parts, [[0, 0, 20, 10], [900, 500, 910, 510]]);
        assert_eq!(dst.iter().filter(|p| **p != 0).count(), 300);
        assert!(
            d.render(&src, &mut dst, (1000, 600), (1000, 600))
                .is_empty()
        );
        for i in 0..40 {
            d.add(&at(i * 20, i * 12));
            assert!(d.areas.len() <= PARTS);
        }
        let parts = d.render(&src, &mut dst, (1000, 600), (1000, 600));
        assert!((0..40).all(|i| parts.iter().any(|p| p[0] <= i * 20 && p[2] >= i * 20 + 10)));
    }

    #[test]
    fn redraw_changed_rows_and_clip_bounds() {
        let mut d = Damage::default();
        let mut dst = [0; 12];
        let src = [0x25; 48];
        d.add(&InclusiveRectangle {
            left: 2,
            top: 1,
            right: 2,
            bottom: 1,
        });
        d.add(&InclusiveRectangle {
            left: 3,
            top: 2,
            right: u16::MAX,
            bottom: u16::MAX,
        });
        d.render(&src, &mut dst, (4, 3), (4, 3));
        assert_eq!(dst, [0, 0, 0, 0, 0, 0, 0x252525, 0, 0, 0, 0, 0x252525]);
        d.render(&[0; 48], &mut dst, (4, 3), (4, 3));
        assert_eq!(dst[11], 0x252525);
    }

    #[test]
    fn smooth_scaling_has_no_seams() {
        let (size, window) = ((40, 30), (60, 45));
        let mut src = vec![0u8; size.0 * size.1 * 4];
        let mut d = Damage {
            smooth: true,
            ..Default::default()
        };
        let mut dst = vec![0; window.0 * window.1];
        d.full();
        d.render(&src, &mut dst, size, window);
        // Change a part, and draw only that. It must equal a complete picture.
        for y in 10..=19 {
            for x in 10..=14 {
                src[(y * size.0 + x) * 4..][..3].copy_from_slice(&[
                    (x * 16) as u8,
                    200,
                    (y * 9) as u8,
                ]);
            }
        }
        d.add(&InclusiveRectangle {
            left: 10,
            top: 10,
            right: 14,
            bottom: 19,
        });
        d.render(&src, &mut dst, size, window);
        let mut whole = vec![0; window.0 * window.1];
        d.full();
        d.render(&src, &mut whole, size, window);
        assert!(dst == whole);
        assert_eq!(mix(0x102030, 0x102030, 77), 0x102030);
        assert_eq!(mix(0, 0xffffff, 128), 0x7f7f7f);
        assert_eq!(between(0, 60, 40), (0, 1, 0));
        assert_eq!(between(59, 60, 40).1, 39);
    }

    #[test]
    fn every_mapped_click_hits_the_displayed_pixel() {
        let mut d = Damage::default();
        let mut src = vec![0u8; 13 * 7 * 4];
        for (i, p) in src.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            p[2] = (i + 1) as u8;
        }
        for window in [(53, 15), (9, 17), (13, 7), (7, 4), (24, 17)] {
            let mut dst = vec![0; window.0 * window.1];
            d.full();
            d.render(&src, &mut dst, (13, 7), window);
            for y in 0..window.1 {
                for x in 0..window.0 {
                    let v = pointer((x as f32, y as f32), window, (13, 7))
                        .map(|p| u32::from(p.y) * 13 + u32::from(p.x) + 1)
                        .unwrap_or(0);
                    assert_eq!(dst[y * window.0 + x], v);
                }
            }
        }
    }
}
