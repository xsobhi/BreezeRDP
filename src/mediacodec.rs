//! H.264, HEVC and AV1 through the phone's own decoder (the NDK's MediaCodec), giving the
//! planes to the graphics channel. It is offered to a computer only after
//! `client::tested_h264` has seen a known picture come out right.
use ironrdp_egfx::decode::{DecoderError, DecoderResult, Yuv420Frame};

/// How a decoder lays a picture out in its buffer.
#[derive(Default, Clone, Copy)]
struct Layout {
    /// 19: three planes. 21: one brightness plane, one of color pairs.
    color: i32,
    stride: usize,
    rows: usize,
    left: usize,
    top: usize,
    width: usize,
    height: usize,
}

/// The visible part as three planes without gaps.
fn planes(buffer: &[u8], at: Layout) -> DecoderResult<Yuv420Frame> {
    let odd = || DecoderError::msg("an unknown picture layout");
    let Layout {
        color,
        stride,
        rows,
        left,
        top,
        width,
        height,
    } = at;
    if width == 0 || height == 0 || left + width > stride || top + height > rows {
        return Err(odd());
    }
    let take = |from: usize, step: usize, width: usize| {
        let last = from + (width - 1) * step;
        buffer
            .get(from..=last)
            .map(|row| row.iter().step_by(step))
            .ok_or_else(odd)
    };
    let mut y = Vec::with_capacity(width * height);
    for row in top..top + height {
        y.extend(take(row * stride + left, 1, width)?);
    }
    // Where the first U and V are, their line length and the step between two.
    let (u, v, line, step) = match color {
        19 => (
            stride * rows,
            stride * rows + stride / 2 * (rows / 2),
            stride / 2,
            1,
        ),
        21 => (stride * rows, stride * rows + 1, stride, 2),
        _ => return Err(odd()),
    };
    let half = width.div_ceil(2);
    let chroma = |start: usize| -> DecoderResult<Vec<u8>> {
        let mut plane = Vec::with_capacity(half * height.div_ceil(2));
        for row in top / 2..top / 2 + height.div_ceil(2) {
            plane.extend(take(start + row * line + left / 2 * step, step, half)?);
        }
        Ok(plane)
    };
    let (u, v) = (chroma(u)?, chroma(v)?);
    let size = |n: usize| u16::try_from(n).map_err(|_| odd());
    Yuv420Frame::new(size(width)?, size(height)?, y, width, u, v, half)
}

/// Numbered as the phone's line figures tell it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Video {
    H264 = 1,
    Hevc = 2,
    Av1 = 3,
}

/// In front of every AV1 picture, see [`crate::paint::AV1`].
pub const AV1_MARK: [u8; 4] = crate::paint::AV1.to_be_bytes();

/// What a picture is, and it without the mark. AV1 says so itself. Of the other
/// two only HEVC has settings for the whole video (they start 40 01), and only
/// H.264 a unit of kind 7; without either, as between key pictures, it stays
/// HEVC if it was.
fn format(data: &[u8], was: Video) -> (Video, &[u8]) {
    if let Some(picture) = data.strip_prefix(&AV1_MARK) {
        return (Video::Av1, picture);
    }
    let starts = || {
        data.windows(3)
            .enumerate()
            .filter(|(_, w)| *w == [0, 0, 1])
            .map(|(i, _)| &data[i + 3..])
    };
    let hevc = starts().any(|unit| unit.starts_with(&[0x40, 1]))
        || was == Video::Hevc && !starts().any(|unit| unit.first().is_some_and(|b| b & 0x9f == 7));
    (if hevc { Video::Hevc } else { Video::H264 }, data)
}

/// Android's own decoders in software have these names.
fn in_hardware(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    !(name.starts_with("omx.google.")
        || name.starts_with("c2.android.")
        || name.starts_with("omx.ffmpeg.")
        || name.ends_with(".sw")
        || name.contains(".sw."))
}

#[cfg(all(target_os = "android", not(test)))]
pub use ndk::{Decoder, hardware};

#[cfg(all(target_os = "android", not(test)))]
mod ndk {
    use super::*;
    use ironrdp_egfx::decode::{DecodedFrame, H264Decoder};
    use std::ffi::{CStr, c_char, c_void};

    #[repr(C)]
    #[derive(Default)]
    struct Info {
        offset: i32,
        size: i32,
        time: i64,
        flags: u32,
    }

    #[link(name = "mediandk")]
    unsafe extern "C" {
        fn AMediaCodec_createDecoderByType(mime: *const c_char) -> *mut c_void;
        fn AMediaCodec_configure(
            codec: *mut c_void,
            format: *mut c_void,
            surface: *mut c_void,
            crypto: *mut c_void,
            flags: u32,
        ) -> i32;
        fn AMediaCodec_start(codec: *mut c_void) -> i32;
        fn AMediaCodec_stop(codec: *mut c_void) -> i32;
        fn AMediaCodec_delete(codec: *mut c_void) -> i32;
        fn AMediaCodec_dequeueInputBuffer(codec: *mut c_void, micros: i64) -> isize;
        fn AMediaCodec_getInputBuffer(
            codec: *mut c_void,
            index: usize,
            size: *mut usize,
        ) -> *mut u8;
        fn AMediaCodec_queueInputBuffer(
            codec: *mut c_void,
            index: usize,
            offset: isize,
            size: usize,
            time: u64,
            flags: u32,
        ) -> i32;
        fn AMediaCodec_dequeueOutputBuffer(
            codec: *mut c_void,
            info: *mut Info,
            micros: i64,
        ) -> isize;
        fn AMediaCodec_getOutputBuffer(
            codec: *mut c_void,
            index: usize,
            size: *mut usize,
        ) -> *mut u8;
        fn AMediaCodec_releaseOutputBuffer(codec: *mut c_void, index: usize, render: bool) -> i32;
        fn AMediaCodec_getOutputFormat(codec: *mut c_void) -> *mut c_void;
        fn AMediaFormat_new() -> *mut c_void;
        fn AMediaFormat_delete(format: *mut c_void) -> i32;
        fn AMediaFormat_setString(format: *mut c_void, key: *const c_char, value: *const c_char);
        fn AMediaFormat_setInt32(format: *mut c_void, key: *const c_char, value: i32);
        fn AMediaFormat_getInt32(format: *mut c_void, key: *const c_char, value: *mut i32) -> bool;
    }

    fn mime(video: Video) -> &'static CStr {
        match video {
            Video::H264 => c"video/avc",
            Video::Hevc => c"video/hevc",
            Video::Av1 => c"video/av01",
        }
    }

    /// Whether the phone's decoder for this is a chip. Its name tells, which the
    /// system gives from Android 9 on; before that: no.
    pub fn hardware(video: Video) -> bool {
        type Get = unsafe extern "C" fn(*mut c_void, *mut *mut c_char) -> i32;
        type Release = unsafe extern "C" fn(*mut c_void, *mut c_char);
        unsafe extern "C" {
            fn dlsym(from: *mut c_void, name: *const c_char) -> *mut c_void;
        }
        // SAFETY: looked up by name in what is loaded (RTLD_DEFAULT is 0 here),
        // so that the library still loads on Android 8; signatures of the NDK.
        unsafe {
            let get = dlsym(std::ptr::null_mut(), c"AMediaCodec_getName".as_ptr());
            let release = dlsym(std::ptr::null_mut(), c"AMediaCodec_releaseName".as_ptr());
            if get.is_null() || release.is_null() {
                return false;
            }
            let get = std::mem::transmute::<*mut c_void, Get>(get);
            let release = std::mem::transmute::<*mut c_void, Release>(release);
            let codec = AMediaCodec_createDecoderByType(mime(video).as_ptr());
            if codec.is_null() {
                return false;
            }
            let mut name = std::ptr::null_mut();
            let mut hardware = false;
            if get(codec, &mut name) == 0 && !name.is_null() {
                hardware = in_hardware(&CStr::from_ptr(name).to_string_lossy());
                release(codec, name);
            }
            AMediaCodec_delete(codec);
            hardware
        }
    }

    struct Codec(*mut c_void, Layout, u64);
    // SAFETY: a MediaCodec may be used from any thread, one at a time.
    unsafe impl Send for Codec {}

    impl Drop for Codec {
        fn drop(&mut self) {
            // SAFETY: created in `start`, deleted once.
            unsafe {
                AMediaCodec_stop(self.0);
                AMediaCodec_delete(self.0);
            }
        }
    }

    fn start(video: Video) -> Option<Codec> {
        let mime = mime(video);
        // SAFETY: the calls in their documented order; the format is deleted,
        // the codec by `Codec`.
        unsafe {
            let codec = AMediaCodec_createDecoderByType(mime.as_ptr());
            if codec.is_null() {
                return None;
            }
            let codec = Codec(codec, Layout::default(), 0);
            let format = AMediaFormat_new();
            AMediaFormat_setString(format, c"mime".as_ptr(), mime.as_ptr());
            for (key, value) in [
                (c"width", 1920),
                (c"height", 1080),
                (c"max-input-size", 4 << 20),
                // Each picture out as soon as it went in (Android 11, and many before).
                (c"low-latency", 1),
                (c"priority", 0),
            ] {
                AMediaFormat_setInt32(format, key.as_ptr(), value);
            }
            let ready = AMediaCodec_configure(
                codec.0,
                format,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            ) == 0;
            AMediaFormat_delete(format);
            (ready && AMediaCodec_start(codec.0) == 0).then_some(codec)
        }
    }

    impl Codec {
        fn read_layout(&mut self) {
            // SAFETY: the format is ours until it is deleted.
            unsafe {
                let format = AMediaCodec_getOutputFormat(self.0);
                let get = |key: &CStr| {
                    let mut value = 0;
                    AMediaFormat_getInt32(format, key.as_ptr(), &mut value)
                        .then_some(value.max(0) as usize)
                };
                let (width, height) = (get(c"width").unwrap_or(0), get(c"height").unwrap_or(0));
                let (left, top) = (
                    get(c"crop-left").unwrap_or(0),
                    get(c"crop-top").unwrap_or(0),
                );
                let crop = |last: Option<usize>, first: usize, whole: usize| {
                    last.map_or(whole, |last| (last + 1).saturating_sub(first))
                };
                self.1 = Layout {
                    color: get(c"color-format").unwrap_or(0) as i32,
                    stride: get(c"stride").unwrap_or(0).max(width),
                    rows: get(c"slice-height").unwrap_or(0).max(height),
                    left,
                    top,
                    width: crop(get(c"crop-right"), left, width),
                    height: crop(get(c"crop-bottom"), top, height),
                };
                AMediaFormat_delete(format);
            }
        }

        fn decode(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
            let failed = DecoderError::msg;
            // SAFETY: each buffer is used only between taking it and handing
            // it back, within the size the codec gives.
            unsafe {
                let input = AMediaCodec_dequeueInputBuffer(self.0, 500_000);
                let input = usize::try_from(input).map_err(|_| failed("the decoder is stuck"))?;
                let mut room = 0;
                let to = AMediaCodec_getInputBuffer(self.0, input, &mut room);
                if to.is_null() || room < data.len() {
                    AMediaCodec_queueInputBuffer(self.0, input, 0, 0, self.2, 0);
                    return Err(failed("a picture too large for the decoder"));
                }
                std::ptr::copy_nonoverlapping(data.as_ptr(), to, data.len());
                self.2 += 1;
                if AMediaCodec_queueInputBuffer(self.0, input, 0, data.len(), self.2, 0) != 0 {
                    return Err(failed("the decoder refused the picture"));
                }
                let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
                while std::time::Instant::now() < until {
                    let mut info = Info::default();
                    let output = AMediaCodec_dequeueOutputBuffer(self.0, &mut info, 10_000);
                    // -2: the layout changed.
                    if output == -2 {
                        self.read_layout();
                    }
                    let Ok(output) = usize::try_from(output) else {
                        continue;
                    };
                    let mut length = 0;
                    let from = AMediaCodec_getOutputBuffer(self.0, output, &mut length);
                    let (offset, size) = (info.offset.max(0) as usize, info.size.max(0) as usize);
                    let picture =
                        (!from.is_null() && size > 0 && offset + size <= length).then(|| {
                            planes(std::slice::from_raw_parts(from.add(offset), size), self.1)
                        });
                    AMediaCodec_releaseOutputBuffer(self.0, output, false);
                    // An older picture that was held back is not this one.
                    if let Some(picture) = picture.filter(|_| info.time as u64 == self.2) {
                        return picture;
                    }
                }
            }
            Err(failed("no picture from the decoder"))
        }
    }

    /// The codec and what the stream is.
    pub struct Decoder(Option<Codec>, Video);

    impl Decoder {
        pub fn new() -> Option<Self> {
            start(Video::H264).map(|codec| Self(Some(codec), Video::H264))
        }
    }

    impl H264Decoder for Decoder {
        fn decode(&mut self, data: &[u8]) -> DecoderResult<DecodedFrame> {
            self.decode_yuv420(data).map(|planes| planes.to_rgba())
        }

        fn decode_yuv420(&mut self, data: &[u8]) -> DecoderResult<Yuv420Frame> {
            let (video, data) = format(data, self.1);
            if video != std::mem::replace(&mut self.1, video) {
                self.0 = None;
            }
            if self.0.is_none() {
                self.0 = start(video);
            }
            let codec = self
                .0
                .as_mut()
                .ok_or_else(|| DecoderError::msg("no decoder"))?;
            let picture = codec.decode(data)?;
            crate::meter::VIDEO.store(video as u8, std::sync::atomic::Ordering::Relaxed);
            Ok(picture)
        }

        fn supports_yuv420(&self) -> bool {
            true
        }

        // A new stream starts with a key frame: a fresh codec for it.
        fn reset(&mut self) {
            self.0 = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stream_says_which_codec_it_is() {
        use Video::*;
        let (avc, hevc) = (include_bytes!("probe.h264"), include_bytes!("probe.hevc"));
        let av1 = include_bytes!("probe.av1");
        let marked = [&AV1_MARK[..], av1].concat();
        let after = |data: &[u8], was| format(data, was).0;
        // H.264, AV1, H.264, HEVC, AV1, H.264 again.
        let mut was = H264;
        for (data, now) in [
            (&avc[..], H264),
            (&marked, Av1),
            (&avc[..], H264),
            (&hevc[..], Hevc),
            (&marked, Av1),
            (&avc[..], H264),
        ] {
            was = after(data, was);
            assert_eq!(was, now);
        }
        assert_eq!(format(&marked, H264).1, av1);
        // A picture between key pictures has no settings.
        let between = [0, 0, 1, 2, 1];
        assert_eq!(after(&between, Hevc), Hevc);
        assert_eq!(after(&[0, 0, 1, 0x41], Av1), H264);
        assert_eq!(after(&[0, 0, 0, 1, 0x41], H264), H264);
        // Unmarked AV1 is never taken for it.
        assert_ne!(after(av1, H264), Av1);
    }

    #[test]
    fn software_decoders_are_known_by_name() {
        for name in [
            "c2.android.hevc.decoder",
            "OMX.google.hevc.decoder",
            "c2.sec.hevc.sw.decoder",
        ] {
            assert!(!in_hardware(name), "{name}");
        }
        for name in [
            "c2.qti.hevc.decoder",
            "OMX.MTK.VIDEO.DECODER.HEVC",
            "c2.exynos.hevc.decoder",
        ] {
            assert!(in_hardware(name), "{name}");
        }
    }

    #[test]
    fn both_layouts_give_the_same_planes_without_padding() {
        // 4x2 visible at (2, 2) in lines of 8, 6 rows.
        let at = |color| Layout {
            color,
            stride: 8,
            rows: 6,
            left: 2,
            top: 2,
            width: 4,
            height: 2,
        };
        let mut three = vec![0; 8 * 6 + 4 * 3 * 2];
        let mut two = vec![0; 8 * 6 + 8 * 3];
        for (i, value) in [1, 2, 3, 4].into_iter().enumerate() {
            (three[8 * 2 + 2 + i], two[8 * 2 + 2 + i]) = (value, value);
            (three[8 * 3 + 2 + i], two[8 * 3 + 2 + i]) = (value + 4, value + 4);
        }
        // Chroma row 1, columns 1 and 2.
        (
            three[48 + 4 + 1],
            three[48 + 4 + 2],
            three[60 + 4 + 1],
            three[60 + 4 + 2],
        ) = (50, 51, 90, 91);
        (
            two[48 + 8 + 2],
            two[48 + 8 + 3],
            two[48 + 8 + 4],
            two[48 + 8 + 5],
        ) = (50, 90, 51, 91);
        for picture in [planes(&three, at(19)), planes(&two, at(21))] {
            let picture = picture.unwrap();
            assert_eq!(picture.luma_row(0), Some(&[1, 2, 3, 4][..]));
            assert_eq!(picture.luma_row(1), Some(&[5, 6, 7, 8][..]));
            assert_eq!(picture.u_row(0), Some(&[50, 51][..]));
            assert_eq!(picture.v_row(0), Some(&[90, 91][..]));
        }
        assert!(planes(&two[..50], at(21)).is_err());
        assert!(planes(&two, at(0x7fa30c04)).is_err());
    }
}
