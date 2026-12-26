//! H.264 for parts of the screen that keep changing, with the OpenH264 library
//! if this computer has it. It is loaded when it is needed and never shipped.
use anyhow::{Result, bail, ensure};
use std::{ffi::c_void, ptr::null_mut, sync::OnceLock};

/// The versions whose structures are the ones below, 2.0 to 2.5.
const NAMES: [&std::ffi::CStr; 2] = [c"libopenh264.so.7", c"libopenh264.so.6"];

#[repr(C)]
struct Version {
    major: u32,
    minor: u32,
    revision: u32,
    reserved: u32,
}

#[repr(C)]
struct Setup {
    usage: i32,
    width: i32,
    height: i32,
    bitrate: i32,
    control: i32,
    frames: f32,
}

#[repr(C)]
struct Source {
    format: i32,
    stride: [i32; 4],
    data: [*const u8; 4],
    width: i32,
    height: i32,
    time: i64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Layer {
    ids: [u8; 3],
    kind: i32,
    layer: u8,
    part: i32,
    count: i32,
    lengths: *const i32,
    data: *const u8,
}

#[repr(C)]
struct Output {
    layers: i32,
    layer: [Layer; 128],
    kind: i32,
    size: i32,
    time: i64,
}

#[repr(C)]
struct Bitrate {
    layer: i32,
    bits: i32,
}

type Handle = *mut *const Table;

#[repr(C)]
struct Table {
    initialize: unsafe extern "C" fn(Handle, *const Setup) -> i32,
    _initialize_more: *const c_void,
    _defaults: *const c_void,
    uninitialize: unsafe extern "C" fn(Handle) -> i32,
    encode: unsafe extern "C" fn(Handle, *const Source, *mut Output) -> i32,
    _parameters: *const c_void,
    _whole: *const c_void,
    set: unsafe extern "C" fn(Handle, i32, *mut c_void) -> i32,
}

const I420: i32 = 23;
/// Few bits first: frames come when the line has room, not at a fixed rate.
const BY_TIME: i32 = 3;
const SET_BITRATE: i32 = 5;
const SET_SKIPPING: i32 = 9;
const SET_TRACE: i32 = 25;
const ALL_LAYERS: i32 = 4;

struct Library {
    create: unsafe extern "C" fn(*mut Handle) -> i32,
    destroy: unsafe extern "C" fn(Handle),
}

fn library() -> Option<&'static Library> {
    static LIBRARY: OnceLock<Option<Library>> = OnceLock::new();
    // SAFETY: the signatures are those of the library's C interface, which its
    // version is checked for. It is never unloaded.
    let load = || unsafe {
        let file = NAMES
            .iter()
            .map(|n| libc::dlopen(n.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL))
            .find(|f| !f.is_null())?;
        let find = |name: &std::ffi::CStr| {
            let found = libc::dlsym(file, name.as_ptr());
            (!found.is_null()).then_some(found)
        };
        let version: unsafe extern "C" fn(*mut Version) =
            std::mem::transmute(find(c"WelsGetCodecVersionEx")?);
        let mut is = std::mem::zeroed::<Version>();
        version(&mut is);
        (is.major == 2 && is.minor <= 5).then_some(())?;
        Some(Library {
            create: std::mem::transmute::<*mut c_void, _>(find(c"WelsCreateSVCEncoder")?),
            destroy: std::mem::transmute::<*mut c_void, _>(find(c"WelsDestroySVCEncoder")?),
        })
    };
    LIBRARY.get_or_init(load).as_ref()
}

pub fn available() -> bool {
    library().is_some()
}

/// One stream of pictures of one size.
pub struct Film {
    library: &'static Library,
    handle: Handle,
    width: usize,
    height: usize,
    bitrate: i32,
    planes: Vec<u8>,
}

// SAFETY: it belongs to one thread at a time.
unsafe impl Send for Film {}

impl Film {
    /// Sizes are rounded up to 16 by `size`. `speed` is in bytes per second.
    pub fn new(width: usize, height: usize, speed: f64) -> Result<Self> {
        let Some(library) = library() else {
            bail!("no OpenH264 library")
        };
        let (width, height) = size(width, height);
        let mut handle: Handle = null_mut();
        // SAFETY: `handle` is checked before it is used, and `Drop` ends it.
        ensure!(
            unsafe { (library.create)(&mut handle) } == 0 && !handle.is_null(),
            "OpenH264 does not start"
        );
        let mut film = Self {
            library,
            handle,
            width,
            height,
            bitrate: bits(speed, width * height),
            planes: vec![0; width * height * 3 / 2],
        };
        film.set(SET_TRACE, &mut 0i32);
        let setup = Setup {
            usage: 0,
            width: width as i32,
            height: height as i32,
            bitrate: film.bitrate,
            control: BY_TIME,
            frames: 60.,
        };
        // SAFETY: `setup` outlives the call.
        let done = unsafe { ((**film.handle).initialize)(film.handle, &setup) };
        ensure!(done == 0, "OpenH264 refuses {width} x {height}: {done}");
        film.set(SET_SKIPPING, &mut false);
        Ok(film)
    }

    fn set<T>(&mut self, option: i32, value: &mut T) {
        // SAFETY: each option gets the type it wants from the callers.
        unsafe { ((**self.handle).set)(self.handle, option, std::ptr::from_mut(value).cast()) };
    }

    /// The next picture. `row` gives the pixels of one row, 0xffRRGGBB; what is
    /// missing at the right and below repeats the last ones.
    pub fn encode<'a>(
        &mut self,
        rows: impl Iterator<Item = &'a [u32]>,
        speed: f64,
        time: i64,
    ) -> Result<Vec<u8>> {
        let bitrate = bits(speed, self.width * self.height);
        if (bitrate - self.bitrate).abs() * 5 > self.bitrate {
            self.bitrate = bitrate;
            let mut value = Bitrate {
                layer: ALL_LAYERS,
                bits: bitrate,
            };
            self.set(SET_BITRATE, &mut value);
        }
        self.convert(rows);
        let (w, h) = (self.width, self.height);
        let (y, rest) = self.planes.split_at(w * h);
        let (cb, cr) = rest.split_at(w * h / 4);
        let source = Source {
            format: I420,
            stride: [w as i32, w as i32 / 2, w as i32 / 2, 0],
            data: [y.as_ptr(), cb.as_ptr(), cr.as_ptr(), std::ptr::null()],
            width: w as i32,
            height: h as i32,
            time,
        };
        // SAFETY: `source` points into `planes`, which has the size it says.
        // The library fills `out` and keeps what it points to until the next call.
        unsafe {
            let mut out = std::mem::zeroed::<Output>();
            let done = ((**self.handle).encode)(self.handle, &source, &mut out);
            ensure!(done == 0, "OpenH264 failed: {done}");
            let mut data = Vec::with_capacity(out.size.max(0) as usize);
            for layer in &out.layer[..out.layers.clamp(0, 128) as usize] {
                let lengths = std::slice::from_raw_parts(layer.lengths, layer.count as usize);
                let size: i32 = lengths.iter().sum();
                data.extend(std::slice::from_raw_parts(layer.data, size as usize));
            }
            Ok(data)
        }
    }

    /// BT.709 with the full range, as MS-RDPEGFX 3.3.8.3.1 wants it.
    fn convert<'a>(&mut self, rows: impl Iterator<Item = &'a [u32]>) {
        let (w, h) = (self.width, self.height);
        let (luma, rest) = self.planes.split_at_mut(w * h);
        let (cb, cr) = rest.split_at_mut(w * h / 4);
        let part = |p: u32, shift: u32| (p >> shift & 255) as i32;
        let mut row = vec![0u32; w];
        let mut sums = vec![[0i32; 3]; w / 2];
        let mut rows = rows;
        for y in 0..h {
            if let Some(next) = rows.next() {
                row[..next.len()].copy_from_slice(next);
                row[next.len()..].fill(next[next.len() - 1]);
            }
            for (out, &p) in luma[y * w..][..w].iter_mut().zip(&row) {
                *out = ((54 * part(p, 16) + 183 * part(p, 8) + 18 * part(p, 0)) >> 8) as u8;
            }
            for (sum, pair) in sums.iter_mut().zip(row.as_chunks::<2>().0) {
                for (i, s) in sum.iter_mut().enumerate() {
                    let shift = 16 - 8 * i as u32;
                    *s += part(pair[0], shift) + part(pair[1], shift);
                }
            }
            if y % 2 == 1 {
                let at = y / 2 * (w / 2);
                let (cb, cr) = (&mut cb[at..][..w / 2], &mut cr[at..][..w / 2]);
                for ((sum, cb), cr) in sums.iter_mut().zip(cb).zip(cr) {
                    let [r, g, b] = std::mem::take(sum);
                    let byte = |v: i32| ((v >> 10) + 128).clamp(0, 255) as u8;
                    *cb = byte(-29 * r - 99 * g + 128 * b);
                    *cr = byte(128 * r - 116 * g - 12 * b);
                }
            }
        }
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        // SAFETY: made by `new`, and nothing uses it after this.
        unsafe {
            ((**self.handle).uninitialize)(self.handle);
            (self.library.destroy)(self.handle);
        }
    }
}

/// What H.264 can have.
pub fn size(width: usize, height: usize) -> (usize, usize) {
    (width.next_multiple_of(16), height.next_multiple_of(16))
}

/// Most of the line, but the keys and the rest of the desktop need some too.
/// More than 12 bits a second for a pixel can hardly be seen.
fn bits(speed: f64, pixels: usize) -> i32 {
    let most = (pixels as f64 * 12.).clamp(1_000_000., 20_000_000.);
    (speed * 8. * 0.6).clamp(150_000., most) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pictures_become_a_stream() {
        if !available() {
            eprintln!("No OpenH264 here, nothing tested");
            return;
        }
        let (w, h) = (250, 130);
        let mut film = Film::new(w, h, 125_000.).unwrap();
        let mut frame = |n: usize| {
            let pixels: Vec<u32> = (0..w * h)
                .map(|i| 0xff00_0000 | ((i % w + n * 3) as u32 & 255) * 0x01_0101)
                .collect();
            film.encode(pixels.chunks(w), 125_000., n as i64 * 40)
                .unwrap()
        };
        // What it is made of: settings of the stream and a whole picture first,
        // then only changes.
        let kinds = |data: &[u8]| -> Vec<u8> {
            data.windows(4)
                .filter(|p| p[..3] == [0, 0, 1])
                .map(|p| p[3] & 31)
                .collect()
        };
        assert_eq!(kinds(&frame(0))[..3], [7, 8, 5]);
        for n in 1..10 {
            assert!(kinds(&frame(n)).iter().all(|k| *k == 1));
        }
    }

    #[test]
    fn colours_are_full_range() {
        if !available() {
            return;
        }
        let mut film = Film::new(16, 16, 125_000.).unwrap();
        let mut one = |p: u32| {
            film.convert([[p; 16].as_slice(); 16].into_iter());
            (film.planes[0], film.planes[256], film.planes[320])
        };
        assert_eq!(one(0xff00_0000), (0, 128, 128));
        let (y, cb, cr) = one(0xffff_ffff);
        assert!(y >= 254 && cb.abs_diff(128) <= 1 && cr.abs_diff(128) <= 1);
        assert_eq!(one(0xff00_00ff).1, 255);
        assert_eq!(one(0xffff_0000).2, 255);
    }
}
