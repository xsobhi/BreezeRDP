//! Which encoder makes the pictures, and what happens when one fails.
use super::{encode::Encoder, gpu::Gpu, list, settings::Settings};
use crate::game::{order::Order, size::Size};
use anyhow::{Context as _, Result};
use windows::Win32::Media::MediaFoundation::{IMFActivate, MFVideoFormat_H264};

/// The encoders of this computer that are worth a try, best first.
pub struct Encoders {
    kinds: Vec<IMFActivate>,
    failed: u32,
    tell: Box<dyn Fn(String)>,
}

impl Encoders {
    /// `tell` gets what happens to them.
    pub fn new(gpu: &Gpu, tell: impl Fn(String) + 'static) -> Result<Self> {
        let mut kinds = Vec::new();
        if gpu.real() {
            kinds.extend(list::encoders(Some(gpu), &MFVideoFormat_H264)?);
        }
        kinds.extend(list::encoders(None, &MFVideoFormat_H264)?);
        Ok(Self {
            kinds,
            failed: 0,
            tell: Box::new(tell),
        })
    }

    fn name(&self) -> String {
        self.kinds.first().map_or("none".into(), list::name)
    }

    pub fn open(&mut self, gpu: &Gpu, order: &Order) -> Result<Encoder> {
        loop {
            let kind = self.kinds.first().context("No H.264 encoder works")?;
            match Encoder::new(gpu, kind, order.size, order.bitrate) {
                Ok(encoder) => {
                    let Settings { size, refused, .. } = &encoder.settings;
                    let Size { width, height, fps } = size;
                    let name = self.name();
                    (self.tell)(format!(
                        "{name}: {width}x{height} at {fps}, does not know {refused:?}"
                    ));
                    return Ok(encoder);
                }
                Err(e) => self.failed(&e, 1),
            }
        }
    }

    /// Goes on to the next one after `chances` failures.
    pub fn failed(&mut self, error: &anyhow::Error, chances: u32) {
        (self.tell)(format!("{}: {error:#}", self.name()));
        self.failed += 1;
        if self.failed >= chances && !self.kinds.is_empty() {
            self.kinds.remove(0);
            self.failed = 0;
        }
    }
}
