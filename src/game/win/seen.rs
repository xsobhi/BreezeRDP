//! What the self-test's viewer saw of the test picture, in numbers.
use super::{gpu::Gpu, nv12::Nv12, pattern::Reader, play::Stage, show::Label};
use crate::{
    game::numbers::{Way, percent},
    viewer::viewport,
};
use anyhow::Result;
use std::{
    fmt::Write as _,
    time::{Duration, Instant},
};

/// Left out of the numbers: windows open and encoders start.
pub const WARM: Duration = Duration::from_secs(1);

/// Gathers what the viewer saw of the test picture.
pub struct Seen {
    pub zero: Instant,
    pub reader: Reader,
    pub ways: Vec<(Option<u16>, Way)>,
}

impl Stage for Seen {
    fn place(&self, window: (u32, u32)) -> [u32; 4] {
        let window = (window.0 as usize, window.1 as usize);
        let (left, top, width, height) = viewport(window, (16, 9));
        [left, top, width, height].map(|v| v as u32)
    }
    fn labels(&self) -> Vec<Label> {
        Vec::new()
    }
    fn passed(&mut self, way: &Way, gpu: &Gpu, picture: &Nv12) -> Result<()> {
        if way.taken > self.zero + WARM {
            let number = self.reader.number(gpu, picture)?;
            self.ways.push((number, *way));
        }
        Ok(())
    }
}

/// The numbers of one run as text.
pub fn result(seen: &Seen, fps: u32) -> String {
    let mut out = String::new();
    let keys = seen.ways.iter().filter(|(_, w)| w.key).count();
    let damaged = seen.ways.iter().filter(|(n, _)| n.is_none()).count();
    let mut known = None;
    // Repeated pictures of a screen that stands still say nothing about delay.
    let new: Vec<_> = (seen.ways.iter())
        .filter(|(n, w)| n.is_some() && w.shown.is_some() && known.replace(*n) != Some(*n))
        .collect();
    let (Some((_, first)), Some((_, last))) = (new.first(), new.last()) else {
        return "  no picture came through\n".into();
    };
    let seconds = (last.taken - first.taken).as_secs_f64().max(0.001);
    let bytes: usize = seen.ways.iter().map(|(_, w)| w.bytes).sum();
    let (width, height) = last.head.size;
    let _ = writeln!(
        out,
        "  {width}x{height}, {:.1} new pictures/s of {fps}, {:.1} Mbit/s of {:.1} asked for, {keys} key pictures, {damaged} damaged",
        new.len() as f64 / seconds,
        bytes as f64 * 8e-6 / seconds,
        f64::from(last.head.bitrate) * 1e-6,
    );
    let _ = writeln!(
        out,
        "  {:<34}{:>8}{:>8}{:>8}",
        "milliseconds", "middle", "95 %", "longest"
    );
    let mut line = |name: &str, mut values: Vec<f64>| {
        let mut at = |share| percent(&mut values, share);
        let (half, most, all) = (at(50), at(95), at(100));
        let _ = writeln!(out, "  {name:<34}{half:>8.1}{most:>8.1}{all:>8.1}");
        (half, most)
    };
    let names = [
        "screen changed to taken",
        "colours and encoder",
        "line, first to last packet",
        "decoder with its queue",
        "into the window",
    ];
    for (step, name) in names.into_iter().enumerate() {
        line(name, new.iter().map(|(_, w)| w.steps()[step]).collect());
    }
    let ms = |w: &Way| {
        let at = seen.zero + Duration::from_micros(w.head.at.into());
        let shown = w.shown.unwrap_or(w.decoded);
        shown.saturating_duration_since(at).as_secs_f64() * 1e3
    };
    let (half, most) = line(
        "SCREEN CHANGED TO SHOWN",
        new.iter().map(|(_, w)| ms(w)).collect(),
    );
    let gaps = new
        .windows(2)
        .map(|w| (w[1].1.taken - w[0].1.taken).as_secs_f64() * 1e3);
    line("between two new pictures", gaps.collect());
    let met = if half <= 25. && most <= 40. {
        "met"
    } else {
        "NOT met"
    };
    let _ = writeln!(out, "  goal of 25 ms, and 40 ms for 95 %: {met}");
    out
}
