//! What the user's programs play, for the client. Nothing travels in silence.
// shortcut: all displays of a user share one sound server, so the client also
// hears what plays at the others; record single programs if that ever disturbs.
use ironrdp_rdpsnd::{
    pdu::{AudioFormat, WaveFormat},
    server::{NegotiatedFormat, RdpsndError},
};
use ironrdp_server::{
    RdpsndServerHandler, RdpsndServerMessage, RdpsndTransport, ServerEvent, ServerEventSender,
    SoundServerFactory,
};
use std::{
    ffi::{CStr, c_int, c_void},
    io::Read,
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::mpsc::UnboundedSender;

/// Bits per second: hardly worse than the original, and room for the picture.
const OPUS_RATE: c_int = 64_000;
/// Unanswered sound beyond this is left out instead of played late.
const LATE: Duration = Duration::from_millis(1000);
/// Quiet pieces that still go out, so that a tone can fade.
const FADE: u32 = 5;
const RETRY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Opus,
    /// For clients without Opus, like the one of Windows: 178 kbit/s.
    Adpcm,
}

impl Kind {
    fn rate(self) -> u32 {
        match self {
            Self::Opus => 48_000,
            Self::Adpcm => 22_050,
        }
    }

    /// Samples per channel in one piece.
    fn samples(self) -> usize {
        match self {
            Self::Opus => 2880,
            Self::Adpcm => 1017,
        }
    }

    fn format(self) -> AudioFormat {
        let (format, bytes, align, bits, data) = match self {
            Self::Opus => (WaveFormat::OPUS, 192_000, 4, 16, None),
            // As Windows itself lists it. The extra field is samples().
            Self::Adpcm => (
                WaveFormat::DVI_ADPCM,
                22_311,
                1024,
                4,
                Some(1017_u16.to_le_bytes().to_vec()),
            ),
        };
        AudioFormat {
            format,
            n_channels: 2,
            n_samples_per_sec: self.rate(),
            n_avg_bytes_per_sec: bytes,
            n_block_align: align,
            bits_per_sample: bits,
            data,
        }
    }
}

#[derive(Default)]
struct State {
    udp: bool,
    sender: Option<UnboundedSender<ServerEvent>>,
    /// Counts connections. The end of an old one may come after the new one.
    connection: u64,
    kind: Option<Kind>,
    /// Somebody sits at a display.
    here: bool,
    unanswered: usize,
    /// Counts recordings, so that an old one ends.
    turn: u64,
    recorder: Option<Child>,
}

#[derive(Clone, Default)]
pub struct Sound(Arc<Mutex<State>>);

impl Sound {
    pub fn new(udp: bool) -> Self {
        let sound = Self::default();
        sound.0.lock().unwrap().udp = udp;
        sound
    }

    pub fn at(&self, here: bool) {
        self.change(|state| state.here = here);
    }

    fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.0.lock().unwrap();
        let before = (state.here, state.kind, state.connection);
        change(&mut state);
        if before == (state.here, state.kind, state.connection) {
            return;
        }
        state.turn += 1;
        stop(state.recorder.take());
        if let (true, Some(kind)) = (state.here, state.kind) {
            let (sound, turn) = (self.clone(), state.turn);
            std::thread::spawn(move || sound.record(turn, kind));
        }
    }

    fn record(&self, turn: u64, kind: Kind) {
        let Some(mut encoder) = Encoder::new(kind) else {
            return;
        };
        let start = Instant::now();
        loop {
            let recorder = Command::new("parec")
                .args(["--raw", "--format=s16le", "--channels=2"])
                .args(["--device=@DEFAULT_MONITOR@", "--latency-msec=30"])
                .arg(format!("--rate={}", kind.rate()))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn();
            let mut recorder = match recorder {
                Ok(recorder) => recorder,
                Err(e) => return eprintln!("No sound, parec (pulseaudio-utils) is needed: {e}"),
            };
            let mut heard = recorder.stdout.take().expect("piped");
            {
                let mut state = self.0.lock().unwrap();
                if state.turn != turn {
                    return stop(Some(recorder));
                }
                state.recorder = Some(recorder);
            }
            let mut bytes = vec![0; kind.samples() * 4];
            let mut quiet = FADE;
            while heard.read_exact(&mut bytes).is_ok() {
                let samples: Vec<i16> = bytes
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]))
                    .collect();
                quiet = if silent(&samples) { quiet + 1 } else { 0 };
                if quiet > FADE {
                    quiet = FADE;
                    continue;
                }
                let state = self.0.lock().unwrap();
                if state.turn != turn {
                    return;
                }
                let late = LATE.as_millis() as usize * kind.rate() as usize / 1000 / kind.samples();
                if state.unanswered > late {
                    continue;
                }
                if let (Some(sender), Some(data)) = (&state.sender, encoder.encode(&samples)) {
                    let at = start.elapsed().as_millis() as u32;
                    let _ = sender.send(ServerEvent::Rdpsnd(RdpsndServerMessage::Wave(data, at)));
                }
            }
            // The sound server is not there, or starts again.
            let mut state = self.0.lock().unwrap();
            if state.turn != turn {
                return;
            }
            stop(state.recorder.take());
            drop(state);
            std::thread::sleep(RETRY);
        }
    }
}

fn stop(recorder: Option<Child>) {
    if let Some(mut recorder) = recorder {
        let _ = recorder.kill();
        let _ = recorder.wait();
    }
}

fn silent(samples: &[i16]) -> bool {
    samples.iter().all(|s| s.unsigned_abs() < 4)
}

impl ServerEventSender for Sound {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        self.0.lock().unwrap().sender = Some(sender);
    }
}

impl SoundServerFactory for Sound {
    fn transport(&self) -> RdpsndTransport {
        // Only this one can move to UDP.
        if self.0.lock().unwrap().udp {
            RdpsndTransport::Dynamic
        } else {
            RdpsndTransport::Static
        }
    }

    fn build_backend(&self) -> Box<dyn RdpsndServerHandler> {
        let mut kinds = vec![Kind::Adpcm];
        if Opus::new().is_some() {
            kinds.insert(0, Kind::Opus);
        }
        self.change(|state| {
            state.connection += 1;
            (state.kind, state.unanswered) = (None, 0);
        });
        Box::new(Backend {
            sound: self.clone(),
            connection: self.0.lock().unwrap().connection,
            formats: kinds.iter().map(|k| k.format()).collect(),
        })
    }
}

struct Backend {
    sound: Sound,
    connection: u64,
    formats: Vec<AudioFormat>,
}

impl std::fmt::Debug for Backend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Sound")
    }
}

impl Backend {
    fn choose(&self, kind: Option<Kind>) {
        self.sound.change(|state| {
            if state.connection == self.connection {
                state.kind = kind;
            }
        });
    }
}

impl RdpsndServerHandler for Backend {
    fn get_formats(&self) -> &[AudioFormat] {
        &self.formats
    }

    fn choose_format<'a>(
        &mut self,
        common: &'a [NegotiatedFormat],
    ) -> Option<&'a NegotiatedFormat> {
        common.first()
    }

    fn start(&mut self, format: &NegotiatedFormat) -> Result<(), Box<dyn RdpsndError>> {
        self.choose(Some(if format.format().format == WaveFormat::OPUS {
            Kind::Opus
        } else {
            Kind::Adpcm
        }));
        Ok(())
    }

    fn stop(&mut self) {
        self.choose(None);
    }

    fn unconfirmed_waves_changed(&mut self, unconfirmed: usize) {
        let mut state = self.sound.0.lock().unwrap();
        if state.connection == self.connection {
            state.unanswered = unconfirmed;
        }
    }
}

enum Encoder {
    Opus(Opus),
    /// How loud each channel was, which the next block starts from.
    Adpcm([usize; 2]),
}

impl Encoder {
    fn new(kind: Kind) -> Option<Self> {
        Some(match kind {
            Kind::Opus => Self::Opus(Opus::new()?),
            Kind::Adpcm => Self::Adpcm([0; 2]),
        })
    }

    fn encode(&mut self, samples: &[i16]) -> Option<Vec<u8>> {
        match self {
            Self::Opus(opus) => opus.encode(samples),
            Self::Adpcm(index) => Some(adpcm(samples, index)),
        }
    }
}

/// The library of the system, if it has one.
struct Opus {
    encoder: *mut c_void,
    encode: unsafe extern "C" fn(*mut c_void, *const i16, c_int, *mut u8, i32) -> i32,
    destroy: unsafe extern "C" fn(*mut c_void),
}

impl Opus {
    fn new() -> Option<Self> {
        type Create = unsafe extern "C" fn(i32, c_int, c_int, *mut c_int) -> *mut c_void;
        type Control = unsafe extern "C" fn(*mut c_void, c_int, ...) -> c_int;
        const MUSIC: c_int = 2049;
        const SET_BITRATE: c_int = 4002;
        // SAFETY: the names and types of opus.h, unchanged since 1.0. The
        // library stays loaded.
        unsafe {
            let library = libc::dlopen(c"libopus.so.0".as_ptr(), libc::RTLD_NOW);
            if library.is_null() {
                return None;
            }
            let find = |name: &CStr| {
                let found = libc::dlsym(library, name.as_ptr());
                (!found.is_null()).then_some(found)
            };
            let create: Create = std::mem::transmute(find(c"opus_encoder_create")?);
            let control: Control = std::mem::transmute(find(c"opus_encoder_ctl")?);
            let encode = std::mem::transmute(find(c"opus_encode")?);
            let destroy = std::mem::transmute(find(c"opus_encoder_destroy")?);
            let mut wrong = 0;
            let encoder = create(Kind::Opus.rate() as i32, 2, MUSIC, &mut wrong);
            if wrong != 0 || encoder.is_null() {
                return None;
            }
            control(encoder, SET_BITRATE, OPUS_RATE);
            Some(Self {
                encoder,
                encode,
                destroy,
            })
        }
    }

    fn encode(&mut self, samples: &[i16]) -> Option<Vec<u8>> {
        let mut data = vec![0; 4000];
        // SAFETY: two channels, and the room that data has.
        let length = unsafe {
            (self.encode)(
                self.encoder,
                samples.as_ptr(),
                (samples.len() / 2) as c_int,
                data.as_mut_ptr(),
                data.len() as i32,
            )
        };
        data.truncate(usize::try_from(length).ok()?);
        Some(data)
    }
}

impl Drop for Opus {
    fn drop(&mut self) {
        // SAFETY: made by new(), used by nobody else.
        unsafe { (self.destroy)(self.encoder) };
    }
}

const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449,
    494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066, 2272,
    2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630, 9493,
    10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794, 32767,
];

/// The change a code stands for. Moves `index` to the next step.
fn change(code: u8, index: &mut usize) -> i32 {
    let step = STEPS[*index];
    let mut change = step >> 3;
    for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
        if code & bit != 0 {
            change += part;
        }
    }
    *index = match code & 7 {
        0..4 => index.saturating_sub(1),
        large => (*index + usize::from(large - 3) * 2).min(88),
    };
    if code & 8 != 0 { -change } else { change }
}

/// One block of IMA ADPCM: the first sample of each channel, then eight codes
/// of the left, eight of the right, and so on.
fn adpcm(samples: &[i16], index: &mut [usize; 2]) -> Vec<u8> {
    let mut data = Vec::with_capacity(1024);
    let mut now = [i32::from(samples[0]), i32::from(samples[1])];
    for channel in 0..2 {
        data.extend((now[channel] as i16).to_le_bytes());
        data.extend([index[channel] as u8, 0]);
    }
    for group in samples[2..].chunks_exact(16) {
        for channel in 0..2 {
            for pair in 0..4 {
                let mut code = |at: usize| {
                    let away = i32::from(group[at * 2 + channel]) - now[channel];
                    let steps = (away.abs() * 4 / STEPS[index[channel]]).min(7) as u8;
                    let code = steps | u8::from(away < 0) << 3;
                    now[channel] = (now[channel] + change(code, &mut index[channel]))
                        .clamp(i16::MIN.into(), i16::MAX.into());
                    code
                };
                data.push(code(pair * 2) | code(pair * 2 + 1) << 4);
            }
        }
    }
    data
}

#[cfg(test)]
fn tone(samples: usize, rate: u32) -> Vec<i16> {
    (0..samples)
        .flat_map(|i| {
            let t = i as f32 / rate as f32 * std::f32::consts::TAU;
            [(t * 440.0).sin() * 9000.0, (t * 660.0).sin() * 5000.0]
        })
        .map(|s| s as i16)
        .collect()
}

#[test]
fn adpcm_sounds_like_the_original() {
    let samples = tone(Kind::Adpcm.samples() * 4, Kind::Adpcm.rate());
    let mut index = [0; 2];
    let (mut wrong, mut all) = (0_f64, 0_f64);
    for piece in samples.chunks_exact(Kind::Adpcm.samples() * 2) {
        let data = adpcm(piece, &mut index);
        assert_eq!(data.len(), 1024);
        for channel in 0..2 {
            let head = &data[channel * 4..];
            let mut now = i32::from(i16::from_le_bytes([head[0], head[1]]));
            let mut step = usize::from(head[2]);
            for i in 0..piece.len() / 2 - 1 {
                let byte = data[8 + i / 8 * 8 + channel * 4 + i % 8 / 2];
                now += change(byte >> (i % 2 * 4) & 15, &mut step);
                now = now.clamp(i16::MIN.into(), i16::MAX.into());
                let real = f64::from(piece[(i + 1) * 2 + channel]);
                wrong += (real - f64::from(now)).powi(2);
                all += real * real;
            }
        }
    }
    let quality = 10.0 * (all / wrong).log10();
    assert!(quality > 25.0, "{quality} dB");
}

#[test]
fn opus_is_small_and_silence_is_known() {
    let samples = tone(Kind::Opus.samples(), Kind::Opus.rate());
    assert!(!silent(&samples) && silent(&[0, 3, -3]));
    // Not every machine has the library.
    if let Some(mut opus) = Opus::new() {
        let size = opus.encode(&samples).unwrap().len();
        assert!((20..1200).contains(&size), "{size}");
    }
}
