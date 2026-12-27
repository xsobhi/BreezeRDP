//! H.264 made by the video chip of the Mac.
use super::{Kind, bits, size};
use crate::mac::toolbox::*;
use anyhow::{Context, Result, ensure};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::{Mutex, OnceLock},
};

/// Pictures a second at most, as `tiles` sends them.
const FRAMES: i32 = 60;

/// Whether a small picture really becomes H.264 here.
pub fn available() -> bool {
    static WORKS: OnceLock<bool> = OnceLock::new();
    *WORKS.get_or_init(|| {
        let made = Film::new(256, 256, 125_000.).and_then(|mut film| {
            let row = [0xff80_8080_u32; 256];
            film.encode((0..256).map(|_| &row[..]), 125_000., 0)
        });
        match made {
            Ok(data) => !data.is_empty(),
            Err(e) => {
                eprintln!("No video: {e:#}");
                false
            }
        }
    })
}

/// The size of each picture that became video, for tests.
#[cfg(test)]
pub static MADE: Mutex<Vec<(Kind, usize, usize)>> = Mutex::new(Vec::new());

/// What came out of the last picture.
#[derive(Default)]
struct Made {
    status: i32,
    sample: Option<Owned>,
}

/// HEVC looks the same with about 40 percent less. Where the line is the limit
/// it uses all of it and looks better.
fn rate(kind: Kind, speed: f64, pixels: usize) -> i32 {
    match kind {
        Kind::H264 => bits(speed, pixels),
        Kind::Hevc => bits(speed, pixels).min(bits(f64::MAX, pixels) / 5 * 3),
    }
}

/// One stream of pictures of one size.
pub struct Film {
    kind: Kind,
    session: Owned,
    /// Written by `take`. A box, because the session knows its place.
    made: Box<Mutex<Made>>,
    width: usize,
    height: usize,
    bitrate: i32,
    /// The time of the last picture. Two never have the same.
    time: Option<i64>,
}

extern "C" fn take(with: *mut c_void, _: *mut c_void, status: i32, _: u32, sample: Ref) {
    // SAFETY: `with` is the box of the film, which ends the session before it
    // goes.
    let made = unsafe { &*with.cast::<Mutex<Made>>() };
    *made.lock().unwrap() = Made {
        status,
        sample: Owned::shared(sample),
    };
}

impl Film {
    /// Sizes are rounded up to 16 by `size`. `speed` is in bytes per second.
    pub fn new(width: usize, height: usize, speed: f64) -> Result<Self> {
        Self::of(Kind::H264, width, height, speed)
    }

    pub fn of(kind: Kind, width: usize, height: usize, speed: f64) -> Result<Self> {
        let (width, height) = size(width, height);
        let (format, wide, high) = (
            number(FULL as i32),
            number(width as i32),
            number(height as i32),
        );
        let shared = dictionary(&[]);
        let made = Box::<Mutex<Made>>::default();
        let mut session = null();
        // SAFETY: everything lives through the call; `made` outlives the session.
        let done = unsafe {
            // Not with "low latency rate control": on a slow line that leaves
            // out nearly every large picture. Without it each comes at once
            // too, and `pacing` waits for the line.
            let source = dictionary(&[
                (kCVPixelBufferPixelFormatTypeKey, format.get()),
                (kCVPixelBufferWidthKey, wide.get()),
                (kCVPixelBufferHeightKey, high.get()),
                (kCVPixelBufferIOSurfacePropertiesKey, shared.get()),
            ]);
            VTCompressionSessionCreate(
                null(),
                width as i32,
                height as i32,
                match kind {
                    Kind::H264 => H264,
                    Kind::Hevc => HEVC,
                },
                null(),
                source.get(),
                null(),
                take,
                (&raw const *made).cast_mut().cast(),
                &mut session,
            )
        };
        ensure!(done == 0, "VideoToolbox refuses {width} x {height}: {done}");
        let film = Self {
            kind,
            session: Owned::new(session).context("VideoToolbox gave no session")?,
            made,
            width,
            height,
            bitrate: rate(kind, speed, width * height),
            time: None,
        };
        // SAFETY: constants of the system.
        unsafe {
            // The first is needed, the rest only makes it better.
            film.set(
                kVTCompressionPropertyKey_AllowFrameReordering,
                yes_no(false),
            )?;
            film.set(
                kVTCompressionPropertyKey_ProfileLevel,
                match kind {
                    Kind::H264 => kVTProfileLevel_H264_ConstrainedHigh_AutoLevel,
                    Kind::Hevc => kVTProfileLevel_HEVC_Main_AutoLevel,
                },
            )?;
            film.set(
                kVTCompressionPropertyKey_AverageBitRate,
                number(film.bitrate).get(),
            )?;
            for (key, value) in [
                (kVTCompressionPropertyKey_RealTime, yes_no(true)),
                (
                    kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality,
                    yes_no(false),
                ),
                (
                    kVTCompressionPropertyKey_ExpectedFrameRate,
                    number(FRAMES).get(),
                ),
                // Nothing gets lost on the way, so one whole picture is enough.
                (
                    kVTCompressionPropertyKey_MaxKeyFrameInterval,
                    number(i32::MAX).get(),
                ),
                (
                    kVTCompressionPropertyKey_ColorPrimaries,
                    kCVImageBufferColorPrimaries_ITU_R_709_2,
                ),
                (
                    kVTCompressionPropertyKey_TransferFunction,
                    kCVImageBufferTransferFunction_ITU_R_709_2,
                ),
                (
                    kVTCompressionPropertyKey_YCbCrMatrix,
                    kCVImageBufferYCbCrMatrix_ITU_R_709_2,
                ),
            ] {
                let _ = film.set(key, value);
            }
            let done = VTCompressionSessionPrepareToEncodeFrames(film.session.get());
            ensure!(done == 0, "VideoToolbox does not start: {done}");
        }
        Ok(film)
    }

    fn set(&self, key: Ref, value: Ref) -> Result<()> {
        // SAFETY: a session and constants or objects that live through the call.
        let done = unsafe { VTSessionSetProperty(self.session.get(), key, value) };
        ensure!(done == 0, "VideoToolbox refuses a setting: {done}");
        Ok(())
    }

    /// The next picture. `rows` gives the pixels of one row, 0xffRRGGBB; what is
    /// missing at the right and below repeats the last ones. Empty if the
    /// encoder left it out.
    pub fn encode<'a>(
        &mut self,
        rows: impl Iterator<Item = &'a [u32]>,
        speed: f64,
        time: i64,
    ) -> Result<Vec<u8>> {
        let bitrate = rate(self.kind, speed, self.width * self.height);
        if (bitrate - self.bitrate).abs() * 5 > self.bitrate {
            self.bitrate = bitrate;
            // SAFETY: a constant of the system.
            let key = unsafe { kVTCompressionPropertyKey_AverageBitRate };
            self.set(key, number(bitrate).get())?;
        }
        let time = self.time.map_or(time, |last| time.max(last + 1));
        self.time = Some(time);
        let picture = self.picture(rows)?;
        let at = Time {
            value: time,
            scale: 1000,
            flags: 1,
            epoch: 0,
        };
        *self.made.lock().unwrap() = Made::default();
        // SAFETY: session and picture are alive, and `take` ran when the second
        // call returns.
        let done = unsafe {
            let session = self.session.get();
            match VTCompressionSessionEncodeFrame(
                session,
                picture.get(),
                at,
                NEVER,
                null(),
                null_mut(),
                null_mut(),
            ) {
                0 => VTCompressionSessionCompleteFrames(session, NEVER),
                wrong => wrong,
            }
        };
        ensure!(done == 0, "VideoToolbox failed: {done}");
        let made = std::mem::take(&mut *self.made.lock().unwrap());
        ensure!(made.status == 0, "VideoToolbox failed: {}", made.status);
        #[cfg(test)]
        MADE.lock()
            .unwrap()
            .push((self.kind, self.width, self.height));
        made.sample
            .as_ref()
            .map_or(Ok(Vec::new()), |s| stream(self.kind, s))
    }

    fn picture<'a>(&self, rows: impl Iterator<Item = &'a [u32]>) -> Result<Owned> {
        let mut picture = null();
        // SAFETY: the pool belongs to the session. The planes are as large as
        // rows times bytes for each row, and only used while locked.
        unsafe {
            let pool = VTCompressionSessionGetPixelBufferPool(self.session.get());
            ensure!(!pool.is_null(), "VideoToolbox has no pictures");
            let done = CVPixelBufferPoolCreatePixelBuffer(null(), pool, &mut picture);
            ensure!(done == 0, "No picture for the video: {done}");
            let picture = Owned::new(picture).context("No picture for the video")?;
            let it = picture.get();
            ensure!(
                CVPixelBufferGetPixelFormatType(it) == FULL
                    && CVPixelBufferGetWidth(it) == self.width
                    && CVPixelBufferGetHeight(it) == self.height,
                "The video wants other pictures"
            );
            ensure!(CVPixelBufferLockBaseAddress(it, 0) == 0, "A locked picture");
            let plane = |n, rows| {
                let step = CVPixelBufferGetBytesPerRowOfPlane(it, n);
                let at = CVPixelBufferGetBaseAddressOfPlane(it, n);
                (std::slice::from_raw_parts_mut(at, step * rows), step)
            };
            let (luma, chroma) = (plane(0, self.height), plane(1, self.height / 2));
            convert(rows, self.width, luma, chroma);
            CVPixelBufferUnlockBaseAddress(it, 0);
            Ok(picture)
        }
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        // SAFETY: `take` does not run after this.
        unsafe { VTCompressionSessionInvalidate(self.session.get()) };
    }
}

/// BT.709 with the full range, as MS-RDPEGFX 3.3.8.3.1 wants it.
fn convert<'a>(
    mut rows: impl Iterator<Item = &'a [u32]>,
    width: usize,
    (luma, wide): (&mut [u8], usize),
    (chroma, step): (&mut [u8], usize),
) {
    let mut pair = [vec![0u32; width], vec![0u32; width]];
    let lines = luma.chunks_mut(wide * 2).zip(chroma.chunks_mut(step));
    for (luma, chroma) in lines {
        for (n, luma) in luma.chunks_mut(wide).enumerate() {
            if let Some(next) = rows.next() {
                pair[n][..next.len()].copy_from_slice(next);
                pair[n][next.len()..].fill(next[next.len() - 1]);
            } else if n == 0 {
                let [first, second] = &mut pair;
                first.copy_from_slice(second);
            } else {
                let [first, second] = &mut pair;
                second.copy_from_slice(first);
            }
            for (out, &p) in luma[..width].iter_mut().zip(&pair[n]) {
                let (r, g, b) = (p >> 16 & 255, p >> 8 & 255, p & 255);
                *out = ((13933 * r + 46871 * g + 4732 * b + 32768) >> 16) as u8;
            }
        }
        let [above, below] = &pair;
        let blocks = above
            .as_chunks::<2>()
            .0
            .iter()
            .zip(below.as_chunks::<2>().0);
        for (out, (a, b)) in chroma.as_chunks_mut::<2>().0.iter_mut().zip(blocks) {
            let sum = |shift: u32| {
                let part = |p: u32| (p >> shift & 255) as i32;
                part(a[0]) + part(a[1]) + part(b[0]) + part(b[1])
            };
            let (r, g, b) = (sum(16), sum(8), sum(0));
            let byte = |v: i32| (((v + (1 << 17)) >> 18) + 128).clamp(0, 255) as u8;
            *out = [
                byte(-7509 * r - 25259 * g + 32768 * b),
                byte(32768 * r - 29763 * g - 3005 * b),
            ];
        }
    }
}

/// With start codes, and the settings of the stream in front of a whole picture.
fn stream(kind: Kind, sample: &Owned) -> Result<Vec<u8>> {
    const START: [u8; 4] = [0, 0, 0, 1];
    // SAFETY: what the sample owns lives as long as it, and sizes are those the
    // system gives.
    unsafe {
        let data = CMSampleBufferGetDataBuffer(sample.get());
        ensure!(!data.is_null(), "A video picture without data");
        let mut units = vec![0; CMBlockBufferGetDataLength(data)];
        let done = CMBlockBufferCopyDataBytes(data, 0, units.len(), units.as_mut_ptr());
        ensure!(done == 0, "The video cannot be read: {done}");
        let format = CMSampleBufferGetFormatDescription(sample.get());
        let (mut count, mut header) = (0, 0);
        let set = match kind {
            Kind::H264 => CMVideoFormatDescriptionGetH264ParameterSetAtIndex,
            Kind::Hevc => CMVideoFormatDescriptionGetHEVCParameterSetAtIndex,
        };
        let done = set(format, 0, null_mut(), null_mut(), &mut count, &mut header);
        ensure!(done == 0 && header == 4, "An unknown kind of video");
        let mut out = Vec::with_capacity(units.len() + 128);
        let mut whole = false;
        let mut rest = &units[..];
        let mut body = Vec::with_capacity(units.len());
        while let Some((len, more)) = rest.split_first_chunk::<4>() {
            let len = u32::from_be_bytes(*len) as usize;
            let unit = more.get(..len).context("A cut video picture")?;
            rest = &more[len..];
            let first = unit.first().copied().unwrap_or_default();
            let (key, note) = match kind {
                Kind::H264 => (first & 31 == 5, first & 31 == 6),
                Kind::Hevc => {
                    let unit = first >> 1 & 63;
                    ((16..24).contains(&unit), unit == 39 || unit == 40)
                }
            };
            whole |= key;
            // Notes of the encoder to itself.
            if !unit.is_empty() && !note {
                body.extend(START);
                body.extend(unit);
            }
        }
        for index in (0..count).filter(|_| whole) {
            let (mut at, mut len) = (null(), 0);
            let done = set(format, index, &mut at, &mut len, null_mut(), null_mut());
            ensure!(done == 0, "The video has no settings: {done}");
            out.extend(START);
            out.extend(std::slice::from_raw_parts(at, len));
        }
        out.extend(body);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mac::decode::Decoder;
    use ironrdp_egfx::decode::H264Decoder;
    use std::time::Instant;

    fn kinds(data: &[u8]) -> Vec<u8> {
        data.windows(4)
            .filter(|p| p[..3] == [0, 0, 1])
            .map(|p| p[3] & 31)
            .collect()
    }

    /// Something like a film: soft shapes that move, and a little noise.
    fn scene(w: usize, h: usize, n: usize) -> Vec<u32> {
        let wave = |v: usize| (v % 512).abs_diff(256).min(255) as u32;
        (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let grain = (i * 7919 + n * 104_729) as u32 >> 3 & 7;
                let (r, g) = (wave(x + n * 5), wave(y * 2 + n * 3));
                let b = wave(x + y + n * 7);
                0xff00_0000 | r.max(grain) << 16 | g << 8 | (b ^ grain)
            })
            .collect()
    }

    #[test]
    fn the_chip_makes_a_stream() {
        assert!(available());
        let (w, h) = (250, 130);
        let mut film = Film::new(w, h, 125_000.).unwrap();
        let mut out = null();
        // SAFETY: as in `set`; what comes back is ours.
        let chip = unsafe {
            let key = kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder;
            let done = VTSessionCopyProperty(film.session.get(), key, null(), &mut out);
            (done, out == yes_no(true))
        };
        drop(Owned::new(out));
        println!("made by the chip (error, answer): {chip:?}");
        let mut frame = |n: usize| {
            let pixels = scene(w, h, n);
            film.encode(pixels.chunks(w), 125_000., n as i64 * 40)
                .unwrap()
        };
        // What it is made of: settings of the stream and a whole picture first,
        // then only changes.
        assert_eq!(kinds(&frame(0))[..3], [7, 8, 5]);
        for n in 1..30 {
            assert!(kinds(&frame(n)).iter().all(|k| *k == 1));
        }
    }

    #[test]
    fn hevc_goes_there_and_back() {
        let (w, h) = (320, 192);
        let mut film = Film::of(Kind::Hevc, w, h, 1e6).unwrap();
        let mut decoder = Decoder::new();
        for n in 0..12 {
            let pixels = scene(w, h, n);
            let data = film.encode(pixels.chunks(w), 1e6, n as i64 * 33).unwrap();
            let whole = data.starts_with(&[0, 0, 0, 1, 0x40, 1]);
            assert_eq!(whole, n == 0, "settings only in front of a whole picture");
            let shown = decoder.decode(&data).unwrap();
            assert!(likeness(&pixels, shown.data()) > 32., "picture {n}");
        }
        // The same decoder takes H.264 again.
        let mut film = Film::new(w, h, 1e6).unwrap();
        let pixels = scene(w, h, 0);
        let data = film.encode(pixels.chunks(w), 1e6, 0).unwrap();
        let shown = decoder.decode(&data).unwrap();
        assert!(likeness(&pixels, shown.data()) > 32.);
    }

    /// PSNR in decibels.
    fn likeness(pixels: &[u32], shown: &[u8]) -> f64 {
        let sum: u64 = pixels
            .iter()
            .zip(shown.as_chunks::<4>().0)
            .flat_map(|(p, s)| [(p >> 16, s[0]), (p >> 8, s[1]), (*p, s[2])])
            .map(|(p, s)| u64::from((p as u8).abs_diff(s)).pow(2))
            .sum();
        10. * (65025. * pixels.len() as f64 * 3. / sum.max(1) as f64).log10()
    }

    /// BREEZERDP_PICTURE is a large picture, over which a window moves.
    #[test]
    #[ignore = "a measurement"]
    fn hevc_against_h264() {
        let path = std::env::var("BREEZERDP_PICTURE").unwrap();
        let picture = xcap::image::open(path).unwrap().to_rgb8();
        let (w, h) = (1280, 720);
        let cut = |n: usize| -> Vec<u32> {
            let (x0, y0) = (n * 13, n * 11);
            let at = |i: usize| {
                picture
                    .get_pixel((x0 + i % w) as u32, (y0 + i / w) as u32)
                    .0
            };
            (0..w * h)
                .map(|i| u32::from_be_bytes([255, at(i)[0], at(i)[1], at(i)[2]]))
                .collect()
        };
        let frames: Vec<_> = (0..60).map(cut).collect();
        for kind in [Kind::H264, Kind::Hevc] {
            for target in [150_000., 300_000., 600_000., 1.5e6, 4e6] {
                // `bits` gives video 60 percent of the line.
                let speed = target / 8. / 0.6;
                let mut film = Film::of(kind, w, h, speed).unwrap();
                let mut decoder = Decoder::new();
                let (mut bytes, mut like, mut took) = (0, 0., std::time::Duration::ZERO);
                for (n, pixels) in frames.iter().enumerate() {
                    let start = Instant::now();
                    let data = film
                        .encode(pixels.chunks(w), speed, (n * 1000 / 30) as i64)
                        .unwrap();
                    took += start.elapsed();
                    bytes += data.len();
                    if !data.is_empty() {
                        let shown = decoder.decode(&data).unwrap();
                        like += likeness(pixels, shown.data());
                    }
                }
                println!(
                    "{kind:?} asked {:.2} Mbit/s, came {:.2}, {:.2} dB, {:.1} ms a picture",
                    target / 1e6,
                    bytes as f64 * 8. / 2. / 1e6,
                    like / frames.len() as f64,
                    took.as_secs_f64() * 1000. / frames.len() as f64
                );
            }
        }
    }

    #[test]
    fn colours_survive() {
        let colours = [
            0xff00_0000,
            0xffff_ffff,
            0xffff_0000,
            0xff00_ff00,
            0xff00_00ff,
            0xff80_8080,
            0xfff0_c030,
        ];
        for colour in colours {
            let mut film = Film::new(320, 192, 1e6).unwrap();
            let row = [colour; 320];
            let data = film.encode((0..192).map(|_| &row[..]), 1e6, 0).unwrap();
            let shown = Decoder::new().decode(&data).unwrap();
            assert_eq!((shown.width(), shown.height()), (320, 192));
            let at = &shown.data()[(96 * 320 + 160) * 4..][..3];
            let real = &colour.to_be_bytes()[1..];
            let near = at.iter().zip(real).all(|(a, b)| a.abs_diff(*b) <= 4);
            assert!(near, "{colour:x} became {at:?}");
        }
    }

    /// Prints what `cargo test --release -- --ignored --nocapture speed` measures.
    #[test]
    #[ignore = "a measurement"]
    fn speed_and_size() {
        for (w, h) in [(640, 360), (1280, 720), (1920, 1080)] {
            for speed in [75_000., 250_000., 1_250_000.] {
                let mut film = Film::new(w, h, speed).unwrap();
                let mut decoder = Decoder::new();
                let scenes: Vec<_> = (0..30).map(|n| scene(w, h, n)).collect();
                let (mut made, mut seen) = (Vec::new(), Vec::new());
                let (mut bytes, mut lost, mut wrong) = (0, 0, 0.);
                for n in 0..150 {
                    let pixels = &scenes[n % 30];
                    let start = Instant::now();
                    let data = film.encode(pixels.chunks(w), speed, n as i64 * 33).unwrap();
                    made.push(start.elapsed().as_secs_f64() * 1e3);
                    bytes += data.len();
                    if data.is_empty() {
                        lost += 1;
                        continue;
                    }
                    let start = Instant::now();
                    let shown = decoder.decode_yuv420(&data).unwrap();
                    seen.push(start.elapsed().as_secs_f64() * 1e3);
                    if n % 30 == 29 {
                        let row = shown.luma_row(h / 2).unwrap();
                        let real = &pixels[h / 2 * w..][..w];
                        let off: f64 = row
                            .iter()
                            .zip(real)
                            .map(|(y, p)| {
                                let [_, r, g, b] = p.to_be_bytes().map(f64::from);
                                (0.2126 * r + 0.7152 * g + 0.0722 * b - f64::from(*y)).powi(2)
                            })
                            .sum();
                        wrong += off / w as f64 / 5.;
                    }
                }
                let middle = |v: &mut Vec<f64>| {
                    v.sort_by(f64::total_cmp);
                    (v[v.len() / 2], v[v.len() * 95 / 100])
                };
                println!(
                    "{w}x{h} asked {:.0} kbit/s got {:.0}, encode {:.1?} ms, decode {:.1?} ms, left out {lost}, PSNR {:.1}",
                    f64::from(bits(speed, w * h)) / 1e3,
                    bytes as f64 * 8. / (150. * 0.033) / 1e3,
                    middle(&mut made),
                    middle(&mut seen),
                    10. * (255_f64.powi(2) / wrong.max(1e-9)).log10(),
                );
            }
        }
    }
}
