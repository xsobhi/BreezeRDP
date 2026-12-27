//! The phone's playback behind sound.rs: IMA ADPCM or plain samples through
//! AAudio. Android hands out no Opus decoder here, so it is not offered and the
//! computer falls back to ADPCM.
use crate::adpcm;
use ironrdp_rdpsnd::{
    client::RdpsndClientHandler,
    pdu::{AudioFormat, PitchPdu, VolumePdu, WaveFormat},
};
use std::{
    borrow::Cow,
    sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel},
    time::Duration,
};

const QUIET: Duration = Duration::from_secs(3);

#[derive(Debug, Default)]
pub struct Speaker {
    /// The playing thread and the rate and channels it was opened with.
    queue: Option<(SyncSender<Vec<i16>>, (u32, u16))>,
}

fn playable(f: &AudioFormat) -> bool {
    (f.format == WaveFormat::DVI_ADPCM && f.bits_per_sample == 4
        || f.format == WaveFormat::PCM && f.bits_per_sample == 16)
        && (1..=2).contains(&f.n_channels)
        && (8_000..=48_000).contains(&f.n_samples_per_sec)
}

impl RdpsndClientHandler for Speaker {
    fn get_formats(&self) -> &[AudioFormat] {
        &[]
    }

    // The server's own entries, the small ones first.
    fn choose_formats(&self, server: &[AudioFormat]) -> Vec<AudioFormat> {
        let mut list: Vec<_> = server.iter().filter(|f| playable(f)).cloned().collect();
        list.sort_by_key(|f| f.n_avg_bytes_per_sec);
        list
    }

    fn wave(&mut self, format: &AudioFormat, _: u32, data: Cow<'_, [u8]>) {
        let samples = if format.format == WaveFormat::PCM {
            let pairs = data.as_chunks::<2>().0.iter();
            pairs.map(|p| i16::from_le_bytes(*p)).collect()
        } else {
            let block = usize::from(format.n_block_align);
            adpcm::decode(&data, block, usize::from(format.n_channels))
        };
        let kind = (format.n_samples_per_sec, format.n_channels);
        if self.queue.as_ref().is_none_or(|(_, open)| *open != kind) {
            let (sender, pieces) = sync_channel::<Vec<i16>>(8);
            std::thread::spawn(move || {
                let mut device = None;
                loop {
                    // An open stream keeps the sound path awake: after a quiet
                    // while it is closed, and opened for the next piece.
                    let piece = match pieces.recv_timeout(QUIET) {
                        Ok(piece) => piece,
                        Err(RecvTimeoutError::Timeout) => {
                            device = None;
                            continue;
                        }
                        Err(RecvTimeoutError::Disconnected) => break,
                    };
                    device = device.or_else(|| system::Device::open(kind.0, kind.1));
                    // A device that went away, like pulled headphones, is opened again.
                    if device.as_mut().is_some_and(|d| !d.play(piece)) {
                        device = None;
                    }
                }
            });
            self.queue = Some((sender, kind));
        }
        if let Some((queue, _)) = &self.queue {
            // A full queue means playback is behind: drop rather than lag.
            let _ = queue.try_send(samples);
        }
    }

    fn set_volume(&mut self, _: VolumePdu) {}
    fn set_pitch(&mut self, _: PitchPdu) {}
    fn close(&mut self) {
        self.queue = None;
    }
}

#[cfg(all(target_os = "android", not(test)))]
mod system {
    use std::ffi::c_void;

    #[link(name = "aaudio")]
    unsafe extern "C" {
        fn AAudio_createStreamBuilder(builder: *mut *mut c_void) -> i32;
        fn AAudioStreamBuilder_setFormat(builder: *mut c_void, format: i32);
        fn AAudioStreamBuilder_setChannelCount(builder: *mut c_void, count: i32);
        fn AAudioStreamBuilder_setSampleRate(builder: *mut c_void, rate: i32);
        fn AAudioStreamBuilder_openStream(builder: *mut c_void, stream: *mut *mut c_void) -> i32;
        fn AAudioStreamBuilder_delete(builder: *mut c_void) -> i32;
        fn AAudioStream_requestStart(stream: *mut c_void) -> i32;
        fn AAudioStream_write(
            stream: *mut c_void,
            data: *const c_void,
            frames: i32,
            nanos: i64,
        ) -> i32;
        fn AAudioStream_close(stream: *mut c_void) -> i32;
    }

    pub struct Device(*mut c_void, usize);
    impl Device {
        pub fn open(rate: u32, channels: u16) -> Option<Self> {
            let (mut builder, mut stream) = (std::ptr::null_mut(), std::ptr::null_mut());
            // SAFETY: the AAudio calls in their documented order; the builder is
            // deleted, the stream closed on drop.
            unsafe {
                if AAudio_createStreamBuilder(&mut builder) != 0 {
                    return None;
                }
                AAudioStreamBuilder_setFormat(builder, 1); // 16 bit
                AAudioStreamBuilder_setChannelCount(builder, channels.into());
                AAudioStreamBuilder_setSampleRate(builder, rate as i32);
                let opened = AAudioStreamBuilder_openStream(builder, &mut stream);
                AAudioStreamBuilder_delete(builder);
                if opened != 0 {
                    return None;
                }
                let device = Self(stream, channels.into());
                (AAudioStream_requestStart(stream) == 0).then_some(device)
            }
        }

        pub fn play(&mut self, samples: Vec<i16>) -> bool {
            let mut rest = &samples[..];
            while rest.len() >= self.1 {
                let frames = (rest.len() / self.1) as i32;
                // SAFETY: `rest` holds that many frames.
                let done = unsafe {
                    AAudioStream_write(self.0, rest.as_ptr().cast(), frames, 1_000_000_000)
                };
                if done <= 0 {
                    return false;
                }
                rest = &rest[done as usize * self.1..];
            }
            true
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            // SAFETY: opened above, closed once.
            unsafe { AAudioStream_close(self.0) };
        }
    }
}

// The host's tests compile this file too, without a device to play on.
#[cfg(test)]
mod system {
    pub struct Device;
    impl Device {
        pub fn open(_: u32, _: u16) -> Option<Self> {
            None
        }
        pub fn play(&mut self, _: Vec<i16>) -> bool {
            true
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offers_only_what_it_can_play() {
        let format = |format, rate, bits, bytes| AudioFormat {
            format,
            n_channels: 2,
            n_samples_per_sec: rate,
            n_avg_bytes_per_sec: bytes,
            n_block_align: 4,
            bits_per_sample: bits,
            data: None,
        };
        let server = [
            format(WaveFormat::OPUS, 48_000, 16, 192_000),
            format(WaveFormat::PCM, 44_100, 16, 176_400),
            format(WaveFormat::DVI_ADPCM, 22_050, 4, 22_311),
        ];
        let chosen = Speaker::default().choose_formats(&server);
        assert_eq!(chosen, [server[2].clone(), server[1].clone()]);
    }
}
