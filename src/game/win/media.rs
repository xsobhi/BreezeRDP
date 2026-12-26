//! What encoder and decoder have in common: both are Media Foundation transforms.
use super::gpu::Gpu;
use anyhow::{Context as _, Result};
use std::mem::ManuallyDrop;
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
    },
    core::GUID,
};

/// Call on each thread that encodes or decodes.
pub fn start() -> Result<()> {
    unsafe {
        // Fails only on a thread that is set up already, which works too.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_LITE).context("Media Foundation is not installed")
    }
}

/// Lets a transform use the same graphics card, so that pictures stay on it.
pub struct Share(IMFDXGIDeviceManager);

impl Share {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let (mut token, mut manager) = (0, None);
        unsafe {
            MFCreateDXGIDeviceManager(&mut token, &mut manager).context("Device manager")?;
            let manager = manager.context("No device manager")?;
            (manager.ResetDevice(&gpu.device, token)).context("Device for the manager")?;
            Ok(Self(manager))
        }
    }

    pub fn with(&self, transform: &IMFTransform) -> Result<()> {
        let manager = windows::core::Interface::as_raw(&self.0) as usize;
        let share = unsafe { transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, manager) };
        share.context("It refuses this graphics card")?;
        Ok(())
    }
}

pub fn video(format: &GUID) -> Result<IMFMediaType> {
    unsafe {
        let kind = MFCreateMediaType()?;
        kind.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        kind.SetGUID(&MF_MT_SUBTYPE, format)?;
        Ok(kind)
    }
}

/// Two numbers in one, as sizes and rates are written there.
pub fn two(first: u32, second: u32) -> u64 {
    u64::from(first) << 32 | u64::from(second)
}

/// `fill` writes `length` bytes.
pub fn sample(length: usize, fill: impl FnOnce(&mut [u8])) -> Result<IMFSample> {
    unsafe {
        let buffer = MFCreateMemoryBuffer(length as u32)?;
        let mut start = std::ptr::null_mut();
        buffer.Lock(&mut start, None, None)?;
        fill(std::slice::from_raw_parts_mut(start, length));
        buffer.Unlock()?;
        buffer.SetCurrentLength(length as u32)?;
        around(&buffer)
    }
}

pub fn around(buffer: &IMFMediaBuffer) -> Result<IMFSample> {
    unsafe {
        let sample = MFCreateSample()?;
        sample.AddBuffer(buffer)?;
        Ok(sample)
    }
}

pub fn bytes<T>(sample: &IMFSample, read: impl FnOnce(&[u8]) -> T) -> Result<T> {
    unsafe {
        let buffer = sample.ConvertToContiguousBuffer()?;
        let (mut start, mut length) = (std::ptr::null_mut(), 0);
        buffer.Lock(&mut start, None, Some(&mut length))?;
        let result = read(std::slice::from_raw_parts(start, length as usize));
        buffer.Unlock()?;
        Ok(result)
    }
}

pub enum Output {
    Sample(IMFSample),
    Nothing,
    /// The output has another format now: choose one, then ask again.
    Changed,
}

pub fn output(transform: &IMFTransform) -> Result<Output> {
    unsafe {
        let info = transform.GetOutputStreamInfo(0)?;
        let gives = MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0;
        let own = info.dwFlags & gives as u32 == 0;
        let room = own.then(|| around(&MFCreateMemoryBuffer(info.cbSize.max(1))?));
        let mut out = [MFT_OUTPUT_DATA_BUFFER {
            pSample: ManuallyDrop::new(room.transpose()?),
            ..Default::default()
        }];
        let result = transform.ProcessOutput(0, &mut out, &mut 0);
        let [out] = out;
        drop(ManuallyDrop::into_inner(out.pEvents));
        let sample = ManuallyDrop::into_inner(out.pSample);
        match result {
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(Output::Nothing),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => Ok(Output::Changed),
            Err(e) => Err(e).context("No output"),
            Ok(()) => Ok(sample.map_or(Output::Nothing, Output::Sample)),
        }
    }
}
