//! The test picture as a screen, for sessions that have none.
use super::{
    gpu::Gpu,
    nv12::{View, view},
    pattern::Pattern,
    screen::Source,
};
use anyhow::{Context as _, Result};
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

pub struct Painted {
    pattern: Pattern,
    view: View,
    step: Duration,
    next: Instant,
}

impl Painted {
    pub fn new(gpu: &Gpu, size: (u32, u32), fps: u32) -> Result<Self> {
        let pattern = Pattern::new(gpu, size)?;
        let view = view(gpu, &pattern.frame, DXGI_FORMAT_B8G8R8A8_UNORM);
        Ok(Self {
            view: view.context("Cannot read the test picture")?,
            pattern,
            step: Duration::from_secs(1) / fps,
            next: Instant::now(),
        })
    }
}

impl Source for Painted {
    fn next(&mut self, gpu: &Gpu, wait: Duration) -> Result<Option<Instant>> {
        let left = self.next.saturating_duration_since(Instant::now());
        std::thread::sleep(left.min(wait));
        if left > wait {
            return Ok(None);
        }
        self.next = (self.next + self.step).max(Instant::now());
        self.pattern.draw(gpu);
        Ok(Some(Instant::now()))
    }

    fn view(&self) -> Option<&View> {
        Some(&self.view)
    }
}
