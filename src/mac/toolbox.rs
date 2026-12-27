//! The few functions of VideoToolbox and its relatives that are needed here.
#![allow(non_upper_case_globals)]
use std::{ffi::c_void, ptr::null};

pub type Ref = *const c_void;

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Time {
    pub value: i64,
    pub scale: i32,
    pub flags: u32,
    pub epoch: i64,
}

/// "Not known", which also means "all of them".
pub const NEVER: Time = Time {
    value: 0,
    scale: 0,
    flags: 0,
    epoch: 0,
};

pub type Compressed = extern "C" fn(*mut c_void, *mut c_void, i32, u32, Ref);
pub type Decompressed = extern "C" fn(*mut c_void, *mut c_void, i32, u32, Ref, Time, Time);

#[repr(C)]
pub struct Callback {
    pub call: Decompressed,
    pub with: *mut c_void,
}

pub const H264: u32 = u32::from_be_bytes(*b"avc1");
pub const HEVC: u32 = u32::from_be_bytes(*b"hvc1");
/// Brightness, then both colours in one plane: 0 to 255, or 16 to 235.
pub const FULL: u32 = u32::from_be_bytes(*b"420f");
pub const VIDEO: u32 = u32::from_be_bytes(*b"420v");
/// The session does not exist any more, for example after sleeping.
pub const INVALID_SESSION: i32 = -12903;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFBooleanTrue: Ref;
    static kCFBooleanFalse: Ref;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFRelease(it: Ref);
    fn CFRetain(it: Ref) -> Ref;
    fn CFBooleanGetValue(it: Ref) -> u8;
    fn CFNumberCreate(space: Ref, kind: isize, value: *const c_void) -> Ref;
    fn CFStringCreateWithBytes(space: Ref, at: *const u8, len: isize, code: u32, bom: u8) -> Ref;
    fn CFDictionaryCreate(
        space: Ref,
        keys: *const Ref,
        values: *const Ref,
        count: isize,
        for_keys: *const c_void,
        for_values: *const c_void,
    ) -> Ref;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    pub static kCVPixelBufferPixelFormatTypeKey: Ref;
    pub static kCVPixelBufferWidthKey: Ref;
    pub static kCVPixelBufferHeightKey: Ref;
    pub static kCVPixelBufferIOSurfacePropertiesKey: Ref;
    pub static kCVImageBufferColorPrimaries_ITU_R_709_2: Ref;
    pub static kCVImageBufferTransferFunction_ITU_R_709_2: Ref;
    pub static kCVImageBufferYCbCrMatrix_ITU_R_709_2: Ref;
    pub fn CVPixelBufferPoolCreatePixelBuffer(space: Ref, pool: Ref, out: *mut Ref) -> i32;
    pub fn CVPixelBufferLockBaseAddress(it: Ref, flags: u64) -> i32;
    pub fn CVPixelBufferUnlockBaseAddress(it: Ref, flags: u64) -> i32;
    pub fn CVPixelBufferGetPixelFormatType(it: Ref) -> u32;
    pub fn CVPixelBufferGetWidth(it: Ref) -> usize;
    pub fn CVPixelBufferGetHeight(it: Ref) -> usize;
    pub fn CVPixelBufferGetBaseAddressOfPlane(it: Ref, plane: usize) -> *mut u8;
    pub fn CVPixelBufferGetBytesPerRowOfPlane(it: Ref, plane: usize) -> usize;
    pub fn CVPixelBufferGetHeightOfPlane(it: Ref, plane: usize) -> usize;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    static kCMFormatDescriptionExtension_FullRangeVideo: Ref;
    fn CMFormatDescriptionGetExtension(it: Ref, key: Ref) -> Ref;
    pub fn CMFormatDescriptionEqual(one: Ref, other: Ref) -> u8;
    pub fn CMSampleBufferGetFormatDescription(it: Ref) -> Ref;
    pub fn CMSampleBufferGetDataBuffer(it: Ref) -> Ref;
    pub fn CMSampleBufferCreateReady(
        space: Ref,
        data: Ref,
        format: Ref,
        samples: isize,
        timings: isize,
        timing: *const c_void,
        sizes: isize,
        size: *const usize,
        out: *mut Ref,
    ) -> i32;
    pub fn CMBlockBufferGetDataLength(it: Ref) -> usize;
    pub fn CMBlockBufferCopyDataBytes(it: Ref, from: usize, len: usize, to: *mut u8) -> i32;
    pub fn CMBlockBufferReplaceDataBytes(from: *const u8, it: Ref, at: usize, len: usize) -> i32;
    pub fn CMBlockBufferCreateWithMemoryBlock(
        space: Ref,
        memory: *mut c_void,
        size: usize,
        memory_space: Ref,
        source: *const c_void,
        from: usize,
        len: usize,
        flags: u32,
        out: *mut Ref,
    ) -> i32;
    pub fn CMVideoFormatDescriptionGetH264ParameterSetAtIndex(
        it: Ref,
        index: usize,
        at: *mut *const u8,
        len: *mut usize,
        count: *mut usize,
        header: *mut i32,
    ) -> i32;
    pub fn CMVideoFormatDescriptionGetHEVCParameterSetAtIndex(
        it: Ref,
        index: usize,
        at: *mut *const u8,
        len: *mut usize,
        count: *mut usize,
        header: *mut i32,
    ) -> i32;
    pub fn CMVideoFormatDescriptionCreateFromHEVCParameterSets(
        space: Ref,
        count: usize,
        sets: *const *const u8,
        sizes: *const usize,
        header: i32,
        extensions: Ref,
        out: *mut Ref,
    ) -> i32;
    pub fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        space: Ref,
        count: usize,
        sets: *const *const u8,
        sizes: *const usize,
        header: i32,
        out: *mut Ref,
    ) -> i32;
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    pub static kVTCompressionPropertyKey_RealTime: Ref;
    pub static kVTCompressionPropertyKey_AllowFrameReordering: Ref;
    pub static kVTCompressionPropertyKey_ProfileLevel: Ref;
    pub static kVTCompressionPropertyKey_AverageBitRate: Ref;
    pub static kVTCompressionPropertyKey_ExpectedFrameRate: Ref;
    pub static kVTCompressionPropertyKey_MaxKeyFrameInterval: Ref;
    pub static kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality: Ref;
    pub static kVTCompressionPropertyKey_ColorPrimaries: Ref;
    pub static kVTCompressionPropertyKey_TransferFunction: Ref;
    pub static kVTCompressionPropertyKey_YCbCrMatrix: Ref;
    pub static kVTDecompressionPropertyKey_RealTime: Ref;
    pub static kVTProfileLevel_H264_ConstrainedHigh_AutoLevel: Ref;
    pub static kVTProfileLevel_HEVC_Main_AutoLevel: Ref;
    pub fn VTSessionSetProperty(session: Ref, key: Ref, value: Ref) -> i32;
    #[cfg(test)]
    pub static kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder: Ref;
    #[cfg(test)]
    pub fn VTSessionCopyProperty(session: Ref, key: Ref, space: Ref, out: *mut Ref) -> i32;
    pub fn VTCompressionSessionCreate(
        space: Ref,
        width: i32,
        height: i32,
        codec: u32,
        encoder: Ref,
        source: Ref,
        data_space: Ref,
        call: Compressed,
        with: *mut c_void,
        out: *mut Ref,
    ) -> i32;
    pub fn VTCompressionSessionPrepareToEncodeFrames(session: Ref) -> i32;
    pub fn VTCompressionSessionGetPixelBufferPool(session: Ref) -> Ref;
    pub fn VTCompressionSessionEncodeFrame(
        session: Ref,
        picture: Ref,
        time: Time,
        duration: Time,
        options: Ref,
        with: *mut c_void,
        info: *mut u32,
    ) -> i32;
    pub fn VTCompressionSessionCompleteFrames(session: Ref, until: Time) -> i32;
    pub fn VTCompressionSessionInvalidate(session: Ref);
    pub fn VTDecompressionSessionCreate(
        space: Ref,
        format: Ref,
        decoder: Ref,
        picture: Ref,
        callback: *const Callback,
        out: *mut Ref,
    ) -> i32;
    pub fn VTDecompressionSessionDecodeFrame(
        session: Ref,
        sample: Ref,
        flags: u32,
        with: *mut c_void,
        info: *mut u32,
    ) -> i32;
    pub fn VTDecompressionSessionInvalidate(session: Ref);
    pub fn VTIsHardwareDecodeSupported(codec: u32) -> u8;
}

/// Something of the system that is given back when this goes.
pub struct Owned(Ref);

// SAFETY: the kinds used here may move to another thread; only one uses them.
unsafe impl Send for Owned {}

impl Owned {
    /// Takes over what a function with "Create" or "Copy" in its name returned.
    pub fn new(it: Ref) -> Option<Self> {
        // Not `then_some`: that would make one of nothing, and give it back.
        (!it.is_null()).then(|| Self(it))
    }

    /// Takes part in something that belongs to somebody else.
    pub fn shared(it: Ref) -> Option<Self> {
        // SAFETY: the caller just got it from the system.
        (!it.is_null()).then(|| Self(unsafe { CFRetain(it) }))
    }

    pub fn get(&self) -> Ref {
        self.0
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        // SAFETY: this part of it is ours.
        unsafe { CFRelease(self.0) };
    }
}

pub fn number(value: i32) -> Owned {
    const INT: isize = 9;
    // SAFETY: an int, as the kind says.
    let made = unsafe { CFNumberCreate(null(), INT, (&raw const value).cast()) };
    Owned::new(made).expect("no memory")
}

pub fn text(value: &str) -> Owned {
    const UTF8: u32 = 0x0800_0100;
    // SAFETY: the bytes live through the call and are copied.
    let made =
        unsafe { CFStringCreateWithBytes(null(), value.as_ptr(), value.len() as isize, UTF8, 0) };
    Owned::new(made).expect("no memory")
}

pub fn yes_no(value: bool) -> Ref {
    // SAFETY: constants of the system.
    unsafe {
        if value {
            kCFBooleanTrue
        } else {
            kCFBooleanFalse
        }
    }
}

pub fn dictionary(entries: &[(Ref, Ref)]) -> Owned {
    let (keys, values): (Vec<Ref>, Vec<Ref>) = entries.iter().copied().unzip();
    // SAFETY: as many of both as it says; it keeps a part of each.
    let made = unsafe {
        CFDictionaryCreate(
            null(),
            keys.as_ptr(),
            values.as_ptr(),
            entries.len() as isize,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        )
    };
    Owned::new(made).expect("no memory")
}

/// Does the stream say that it uses all values from 0 to 255?
pub fn full_range(format: &Owned) -> bool {
    // SAFETY: a format; its parts are only looked at.
    unsafe {
        let key = kCMFormatDescriptionExtension_FullRangeVideo;
        let found = CMFormatDescriptionGetExtension(format.get(), key);
        !found.is_null() && CFBooleanGetValue(found) != 0
    }
}
