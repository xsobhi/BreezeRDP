//! A made-up encoder.
use crate::game::{
    order::{Order, Picture, Repair},
    recv::Whole,
    size::Size,
};
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::time::Duration;

pub const FULL: Size = Size {
    width: 1920,
    height: 1080,
    fps: 60,
};

pub fn ms(value: f64) -> Duration {
    Duration::from_secs_f64(value / 1000.)
}

/// Makes "pictures" as large as an encoder would, with the number and the time in front.
pub struct Synthetic {
    /// Can make a change to any older picture, as an encoder with long-term references.
    pub repairs: bool,
    number: u32,
    size: Option<Size>,
    chance: StdRng,
}

impl Synthetic {
    pub fn new(repairs: bool) -> Self {
        Self {
            repairs,
            number: 0,
            size: None,
            chance: StdRng::seed_from_u64(7),
        }
    }

    pub fn picture(&mut self, order: &Order, taken: Duration) -> Picture {
        let same = self.size.replace(order.size) == Some(order.size);
        let base = match order.repair {
            _ if !same => None,
            None => self.number.checked_sub(1),
            Some(Repair::From(good)) if self.repairs => Some(good),
            Some(_) => None,
        };
        let usual = f64::from(order.bitrate) / 8. / f64::from(order.size.fps);
        let part = if base.is_none() { 3. } else { 1. };
        let bytes = (usual * part * self.chance.random_range(0.6..1.4)) as usize;
        let mut data = vec![0; bytes.max(12)];
        data[..4].copy_from_slice(&self.number.to_le_bytes());
        data[4..12].copy_from_slice(&(taken.as_micros() as u64).to_le_bytes());
        for (i, byte) in data.iter_mut().enumerate().skip(12) {
            *byte = (i as u32 ^ self.number.wrapping_mul(0x9E37)) as u8;
        }
        self.number += 1;
        Picture { base, data }
    }

    /// When it was taken. Panics unless every byte is as it was made.
    pub fn check(whole: &Whole) -> Duration {
        let data = &whole.data;
        assert_eq!(data[..4], whole.number.to_le_bytes(), "another picture");
        let filled =
            |(i, b): (usize, &u8)| *b == (i as u32 ^ whole.number.wrapping_mul(0x9E37)) as u8;
        assert!(data.iter().enumerate().skip(12).all(filled), "damaged");
        Duration::from_micros(u64::from_le_bytes(data[4..12].try_into().unwrap()))
    }
}
