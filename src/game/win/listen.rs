//! What this computer plays, to the viewer: recorded at the speakers, as Opus.
use super::audio::{CONFIG, Following, follow};
use crate::game::{
    line::Line,
    sound::{Cutter, RATE, Sound},
    word::{Hint, Word},
};
use anyhow::Result;
use cpal::traits::DeviceTrait as _;
use opus2::{Application, Bitrate, Channels, Encoder};
use quinn::Connection;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// Bits per second. Music without audible loss; each piece is sent twice.
const BITS: i32 = 128_000;

/// Pieces in Opus, for any number of speakers one after the other.
pub struct Packer {
    encoder: Encoder,
    cutter: Cutter,
    number: u32,
    before: Vec<u8>,
    last: Instant,
}

impl Packer {
    pub fn new() -> Result<Self> {
        let mut encoder = Encoder::new(RATE, Channels::Stereo, Application::LowDelay)?;
        encoder.set_bitrate(Bitrate::Bits(BITS))?;
        Ok(Self {
            encoder,
            cutter: Cutter::default(),
            number: 0,
            before: Vec::new(),
            last: Instant::now(),
        })
    }

    pub fn add(&mut self, samples: &[f32], mut send: impl FnMut(Vec<u8>)) {
        // While nothing is played, Windows gives nothing to record.
        if self.last.elapsed() > Duration::from_millis(100) {
            self.cutter.pause();
        }
        self.last = Instant::now();
        let Self {
            encoder,
            cutter,
            number,
            before,
            ..
        } = self;
        cutter.add(samples, |piece, first| {
            let Ok(data) = encoder.encode_vec_float(piece, 500) else {
                return;
            };
            if first {
                before.clear();
            }
            let sound = Sound {
                number: *number,
                first,
                data: &data,
                before,
            };
            send(sound.write());
            *before = data;
            *number += 1;
        });
    }
}

pub struct Listen {
    _following: Following,
}

impl Listen {
    pub fn start(connection: Connection, line: Arc<Line>) -> Self {
        let packer = Arc::new(Mutex::new(Packer::new()));
        let told = AtomicBool::new(false);
        let open = move |device: &cpal::Device, broken| {
            let (packer, connection) = (packer.clone(), connection.clone());
            let hear = move |samples: &[f32], _: &_| {
                if let Ok(packer) = &mut *packer.lock().unwrap() {
                    packer.add(samples, |packet| {
                        let _ = connection.send_datagram(packet.into());
                    });
                }
            };
            // An input made from speakers records what they play.
            Ok(device.build_input_stream(&CONFIG, hear, broken, None)?)
        };
        let trouble = move |e| {
            if !told.swap(true, Relaxed) {
                eprintln!("Game mode has no sound: {e:#}");
                line.say([Word::Hint(Hint::NoSound)]);
            }
        };
        Self {
            _following: follow(open, trouble),
        }
    }
}
