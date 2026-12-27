//! H.264 and HEVC shown with the video chip of the Mac.
use super::toolbox::*;
use ironrdp_egfx::decode::{DecodedFrame, DecoderError, DecoderResult, H264Decoder, Yuv420Frame};
use std::{
    ffi::c_void,
    ptr::{null, null_mut},
    sync::Mutex,
};

#[derive(Default)]
struct Shown {
    status: i32,
    picture: Option<Owned>,
}

struct Session {
    session: Owned,
    format: Owned,
    /// The kind of picture asked for, so that nothing changes the brightness.
    kind: u32,
    /// Written by `take`. A box, because the session knows its place.
    shown: Box<Mutex<Shown>>,
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: `take` does not run after this.
        unsafe { VTDecompressionSessionInvalidate(self.session.get()) };
    }
}

extern "C" fn take(
    with: *mut c_void,
    _: *mut c_void,
    status: i32,
    _: u32,
    picture: Ref,
    _: Time,
    _: Time,
) {
    // SAFETY: `with` is the box of the session, which ends before the box goes.
    let shown = unsafe { &*with.cast::<Mutex<Shown>>() };
    *shown.lock().unwrap() = Shown {
        status,
        picture: Owned::shared(picture),
    };
}

#[derive(Default)]
pub struct Decoder {
    /// HEVC, which has one more kind of settings, in front of the others.
    hevc: bool,
    video: Vec<u8>,
    /// The settings of the stream as they came last: one, and one or more for
    /// its pictures.
    stream: Vec<u8>,
    pictures: Vec<Vec<u8>>,
    /// They are not those of the session.
    fresh: bool,
    session: Option<Session>,
}

/// The number that settings for pictures have, by which new ones replace old.
fn number_of(unit: &[u8]) -> Option<u32> {
    let mut bits = [0; 8];
    let start = unit.get(1..)?;
    let len = start.len().min(8);
    bits[..len].copy_from_slice(&start[..len]);
    let bits = u64::from_be_bytes(bits);
    let zeros = bits.leading_zeros();
    // At most 255.
    (zeros <= 8).then(|| (bits << zeros >> (63 - zeros)) as u32 - 1)
}

fn wrong(what: &str, status: i32) -> DecoderError {
    DecoderError::msg(format!("{what}: {status}"))
}

fn check(what: &str, status: i32) -> DecoderResult<()> {
    if status == 0 {
        Ok(())
    } else {
        Err(wrong(what, status))
    }
}

/// The parts of a stream with start codes, or with lengths in front.
fn units(data: &[u8]) -> Vec<&[u8]> {
    let mut found = Vec::new();
    if data.starts_with(&[0, 0, 1]) || data.starts_with(&[0, 0, 0, 1]) {
        let starts: Vec<usize> = (0..data.len().saturating_sub(2))
            .filter(|&i| data[i..i + 3] == [0, 0, 1])
            .collect();
        for (n, &start) in starts.iter().enumerate() {
            let end = starts.get(n + 1).copied().unwrap_or(data.len());
            let mut unit = &data[start + 3..end];
            // Zeros at the end belong to the next start code.
            while let [rest @ .., 0] = unit {
                unit = rest;
            }
            found.push(unit);
        }
    } else {
        let mut rest = data;
        while let Some((len, more)) = rest.split_first_chunk::<4>() {
            let len = u32::from_be_bytes(*len) as usize;
            let Some(unit) = more.get(..len) else { break };
            found.push(unit);
            rest = &more[len..];
        }
    }
    found.retain(|unit| !unit.is_empty());
    found
}

impl Decoder {
    pub fn new() -> Self {
        Self::default()
    }

    /// A session for the settings there are now.
    /// If they do not work, no old session may take what follows.
    fn prepare(&mut self) -> DecoderResult<&Session> {
        let old = self.session.take();
        if self.stream.is_empty() || self.pictures.is_empty() {
            return Err(DecoderError::msg("a picture before the settings"));
        }
        let mut format = null();
        let video = self.hevc.then_some(&self.video);
        let sets = || {
            let stream = std::iter::once(&self.stream);
            video.into_iter().chain(stream).chain(&self.pictures)
        };
        let at: Vec<_> = sets().map(|s| s.as_ptr()).collect();
        let sizes: Vec<_> = sets().map(Vec::len).collect();
        // SAFETY: the sets with their sizes, copied by the call.
        let done = unsafe {
            let (count, at, sizes) = (at.len(), at.as_ptr(), sizes.as_ptr());
            if self.hevc {
                let make = CMVideoFormatDescriptionCreateFromHEVCParameterSets;
                make(null(), count, at, sizes, 4, null(), &mut format)
            } else {
                let make = CMVideoFormatDescriptionCreateFromH264ParameterSets;
                make(null(), count, at, sizes, 4, &mut format)
            }
        };
        check("unusable settings", done)?;
        let format = Owned::new(format).ok_or_else(|| DecoderError::msg("no format"))?;
        let same = |s: &Session| {
            // SAFETY: both are alive.
            unsafe { CMFormatDescriptionEqual(s.format.get(), format.get()) != 0 }
        };
        let session = match old.filter(same) {
            Some(session) => session,
            None => Session::new(format)?,
        };
        Ok(self.session.insert(session))
    }
}

impl Session {
    fn new(format: Owned) -> DecoderResult<Self> {
        // MS-RDPEGFX uses the values as they are. The system would stretch
        // those of a stream that does not say "full range".
        let kind = if full_range(&format) { FULL } else { VIDEO };
        let shown = Box::<Mutex<Shown>>::default();
        let callback = Callback {
            call: take,
            with: (&raw const *shown).cast_mut().cast(),
        };
        let mut session = null();
        // SAFETY: everything lives through the call; `shown` outlives the session.
        let session = unsafe {
            let number = number(kind as i32);
            let wanted = dictionary(&[(kCVPixelBufferPixelFormatTypeKey, number.get())]);
            let done = VTDecompressionSessionCreate(
                null(),
                format.get(),
                null(),
                wanted.get(),
                &callback,
                &mut session,
            );
            check("no decoder", done)?;
            let session = Owned::new(session).ok_or_else(|| DecoderError::msg("no decoder"))?;
            // Only a wish.
            VTSessionSetProperty(
                session.get(),
                kVTDecompressionPropertyKey_RealTime,
                yes_no(true),
            );
            session
        };
        Ok(Self {
            session,
            format,
            kind,
            shown,
        })
    }

    /// `data` has lengths in front of its parts.
    fn show(&self, data: &[u8]) -> Result<Owned, i32> {
        let done = |status: i32| if status == 0 { Ok(()) } else { Err(status) };
        *self.shown.lock().unwrap() = Shown::default();
        // SAFETY: the block owns a copy of `data`. Without flags the last call
        // returns after `take` ran.
        unsafe {
            const NOW: u32 = 1;
            let (mut block, mut sample) = (null(), null());
            done(CMBlockBufferCreateWithMemoryBlock(
                null(),
                null_mut(),
                data.len(),
                null(),
                null(),
                0,
                data.len(),
                NOW,
                &mut block,
            ))?;
            let block = Owned::new(block).ok_or(-1)?;
            done(CMBlockBufferReplaceDataBytes(
                data.as_ptr(),
                block.get(),
                0,
                data.len(),
            ))?;
            done(CMSampleBufferCreateReady(
                null(),
                block.get(),
                self.format.get(),
                1,
                0,
                null(),
                1,
                &data.len(),
                &mut sample,
            ))?;
            let sample = Owned::new(sample).ok_or(-1)?;
            done(VTDecompressionSessionDecodeFrame(
                self.session.get(),
                sample.get(),
                0,
                null_mut(),
                null_mut(),
            ))?;
        }
        let shown = std::mem::take(&mut *self.shown.lock().unwrap());
        done(shown.status)?;
        shown.picture.ok_or(-1)
    }

    fn planes(&self, picture: &Owned) -> DecoderResult<Yuv420Frame> {
        const READ: u64 = 1;
        let it = picture.get();
        // SAFETY: the planes are only read while locked, and are as large as
        // rows times bytes for each row.
        unsafe {
            if CVPixelBufferGetPixelFormatType(it) != self.kind {
                return Err(DecoderError::msg("another kind of picture"));
            }
            check("a locked picture", CVPixelBufferLockBaseAddress(it, READ))?;
            let (w, h) = (CVPixelBufferGetWidth(it), CVPixelBufferGetHeight(it));
            let (half, rows) = (w.div_ceil(2), h.div_ceil(2));
            let plane = |n, wide, rows| {
                let step = CVPixelBufferGetBytesPerRowOfPlane(it, n);
                let at = CVPixelBufferGetBaseAddressOfPlane(it, n);
                let there = CVPixelBufferGetHeightOfPlane(it, n);
                let fits = !at.is_null() && step >= wide && wide > 0 && there >= rows;
                fits.then(|| (std::slice::from_raw_parts(at, step * rows), step))
            };
            let (Some((luma, wide)), Some((chroma, step))) =
                (plane(0, w, h), plane(1, half * 2, rows))
            else {
                CVPixelBufferUnlockBaseAddress(it, READ);
                return Err(DecoderError::msg("a picture without its planes"));
            };
            let y = luma.chunks(wide).flat_map(|r| &r[..w]).copied().collect();
            let (mut u, mut v) = (vec![0; half * rows], vec![0; half * rows]);
            let lines = u.chunks_mut(half).zip(v.chunks_mut(half));
            for ((u, v), row) in lines.zip(chroma.chunks(step)) {
                for ((u, v), both) in u.iter_mut().zip(v).zip(row.as_chunks::<2>().0) {
                    [*u, *v] = *both;
                }
            }
            CVPixelBufferUnlockBaseAddress(it, READ);
            let side = |n| u16::try_from(n).map_err(|_| DecoderError::msg("too large"));
            Yuv420Frame::new(side(w)?, side(h)?, y, w, u, v, half)
        }
    }
}

/// Whether the chip shows HEVC too.
pub fn hevc() -> bool {
    // SAFETY: a question.
    unsafe { VTIsHardwareDecodeSupported(HEVC) != 0 }
}

impl H264Decoder for Decoder {
    fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
        Ok(self.decode_yuv420(data)?.to_rgba())
    }

    fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
        let mut parts = Vec::with_capacity(data.len() + 16);
        let units = units(data);
        // The settings for the whole video come first, and only HEVC has them.
        if let Some(video) = units.iter().find(|u| u.starts_with(&[0x40, 1])) {
            if !self.hevc || self.video != *video {
                *self = Self {
                    hevc: true,
                    video: video.to_vec(),
                    session: self.session.take(),
                    ..Self::default()
                };
            }
        } else if self.hevc && units.iter().any(|u| u[0] & 0x9f == 7) {
            *self = Self::default();
        }
        for unit in units {
            // As H.264 numbers them.
            let kind = match unit[0] >> 1 & 63 {
                _ if !self.hevc => unit[0] & 31,
                33 => 7,
                34 => 8,
                0..32 => 1,
                _ => 0,
            };
            match kind {
                7 if self.stream != unit => {
                    (self.stream, self.fresh) = (unit.to_vec(), true);
                    self.pictures.clear();
                }
                8 if !self.pictures.iter().any(|p| p == unit) => {
                    // The number comes after a header of one byte, or of two.
                    let header = usize::from(self.hevc);
                    let number = number_of(&unit[header.min(unit.len())..]);
                    self.pictures
                        .retain(|p| number_of(&p[header.min(p.len())..]) != number);
                    self.pictures.push(unit.to_vec());
                    self.fresh = true;
                }
                1..=5 => {
                    parts.extend((unit.len() as u32).to_be_bytes());
                    parts.extend(unit);
                }
                _ => {}
            }
        }
        if parts.is_empty() {
            return Err(DecoderError::msg("no picture in the data"));
        }
        if self.fresh || self.session.is_none() {
            self.prepare()?;
            self.fresh = false;
        }
        let session = self.session.as_ref().expect("prepared");
        match session.show(&parts) {
            Ok(picture) => session.planes(&picture),
            Err(status) => {
                if status == INVALID_SESSION {
                    // The next whole picture starts another one.
                    self.session = None;
                }
                Err(wrong("VideoToolbox cannot show it", status))
            }
        }
    }

    fn supports_yuv420(&self) -> bool {
        true
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

#[test]
fn new_settings_replace_those_with_their_number() {
    // 1 is 0, 010 is 1, 011 is 2, 00100 is 3.
    let numbers = [0b1000_0000, 0b0100_0000, 0b0110_0000, 0b0010_0000];
    assert_eq!(
        numbers.map(|b| number_of(&[8, b])),
        [Some(0), Some(1), Some(2), Some(3)]
    );
    assert_eq!(number_of(&[8, 0, 0b1000_0000, 0]), Some(255));
    assert_eq!((number_of(&[8]), number_of(&[8, 0, 0])), (None, None));
}

#[test]
fn parts_of_a_stream() {
    let codes = [0, 0, 0, 1, 7, 9, 0, 0, 1, 8, 5, 0, 0, 0, 1, 5, 1, 2];
    assert_eq!(units(&codes), [&[7, 9][..], &[8, 5], &[5, 1, 2]]);
    let lengths = [0, 0, 0, 2, 7, 9, 0, 0, 0, 3, 5, 1, 2];
    assert_eq!(units(&lengths), [&[7, 9][..], &[5, 1, 2]]);
    assert!(units(&[0, 0, 0, 9, 5]).is_empty() && units(&[]).is_empty());
    assert!(Decoder::new().decode(&[0, 0, 0, 1, 5, 1]).is_err());
}
