//! The host's sound on this computer's speakers.
use super::audio::{CONFIG, Following, follow};
use crate::game::{
    ear::{Decode, Ear},
    sound::{RATE, Sound},
};
use anyhow::Result;
use cpal::traits::DeviceTrait as _;
use opus2::{Channels, Decoder};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering::Relaxed},
};

pub struct Opus(Decoder);

impl Opus {
    pub fn new() -> Result<Self> {
        Ok(Self(Decoder::new(RATE, Channels::Stereo)?))
    }
}

impl Decode for Opus {
    fn piece(&mut self, data: Option<&[u8]>, out: &mut [f32]) {
        // Without data Opus goes on from the last piece and fades out.
        if self
            .0
            .decode_float(data.unwrap_or(&[]), out, false)
            .is_err()
        {
            out.fill(0.);
        }
    }
}

pub struct Speaker {
    ear: Arc<Mutex<Ear<Opus>>>,
    _following: Following,
}

impl Speaker {
    pub fn start() -> Result<Self> {
        let ear = Arc::new(Mutex::new(Ear::new(Opus::new()?)));
        let mouth = ear.clone();
        let open = move |device: &cpal::Device, broken| {
            let ear = mouth.clone();
            let fill = move |out: &mut [f32], _: &_| {
                ear.lock().unwrap().fill(out.as_chunks_mut().0);
            };
            Ok(device.build_output_stream(&CONFIG, fill, broken, None)?)
        };
        let told = AtomicBool::new(false);
        let trouble = move |e| {
            if !told.swap(true, Relaxed) {
                eprintln!("Game mode cannot play sound here: {e:#}");
            }
        };
        Ok(Self {
            ear,
            _following: follow(open, trouble),
        })
    }

    pub fn hear(&self, packet: &[u8]) {
        if let Some(sound) = Sound::read(packet) {
            self.ear.lock().unwrap().hear(&sound);
        }
    }
}
