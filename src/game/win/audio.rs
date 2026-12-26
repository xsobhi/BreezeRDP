//! What recording and playing have in common: both follow the speakers that
//! Windows uses at the moment.
use crate::game::sound::RATE;
use anyhow::{Context as _, Result};
use cpal::{
    BufferSize, Device, Stream, StreamConfig, StreamError,
    traits::{DeviceTrait as _, HostTrait as _, StreamTrait as _},
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

/// Windows converts to and from what the speakers want.
pub const CONFIG: StreamConfig = StreamConfig {
    channels: 2,
    sample_rate: RATE,
    buffer_size: BufferSize::Default,
};

/// Ends its thread when it is dropped.
pub struct Following(Arc<AtomicBool>);
impl Drop for Following {
    fn drop(&mut self) {
        self.0.store(true, Relaxed);
    }
}

/// `open` starts recording or playing, and calls what it is given when that
/// breaks. Called again whenever the speakers change.
pub fn follow<F>(open: F, trouble: impl Fn(anyhow::Error) + Send + 'static) -> Following
where
    F: Fn(&Device, Box<dyn FnMut(StreamError) + Send>) -> Result<Stream> + Send + 'static,
{
    let over = Arc::new(AtomicBool::new(false));
    let end = over.clone();
    std::thread::spawn(move || {
        let speakers = || cpal::default_host().default_output_device();
        let id = |device: &Device| device.id().ok();
        while !end.load(Relaxed) {
            let broken = Arc::new(AtomicBool::new(false));
            let bell = broken.clone();
            let run = || {
                let device = speakers().context("No speakers")?;
                let stream = open(&device, Box::new(move |_| bell.store(true, Relaxed)))?;
                stream.play()?;
                anyhow::Ok((stream, id(&device)))
            };
            match run() {
                // It says nothing when other speakers are chosen, so ask.
                Ok((_stream, used)) => {
                    let same = || speakers().as_ref().and_then(id) == used;
                    while !end.load(Relaxed) && !broken.load(Relaxed) && same() {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
                Err(e) => {
                    trouble(e);
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
        }
    });
    Following(over)
}
