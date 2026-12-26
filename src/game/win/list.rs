//! The encoders this computer has.
use super::gpu::Gpu;
use anyhow::{Context as _, Result};
use windows::{
    Win32::{Media::MediaFoundation::*, System::Com::CoTaskMemFree},
    core::GUID,
};

/// Those of the graphics card in `gpu`, best first. Windows' own on the processor
/// if `gpu` is None.
pub fn encoders(gpu: Option<&Gpu>, format: &GUID) -> Result<Vec<IMFActivate>> {
    let kind = |format: &GUID| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: *format,
    };
    let (input, output) = (kind(&MFVideoFormat_NV12), kind(format));
    let (mut found, mut count) = (std::ptr::null_mut(), 0);
    let mut only = None;
    unsafe {
        MFCreateAttributes(&mut only, 1)?;
        let only = only.context("No attributes")?;
        let mut from = MFT_ENUM_FLAG_SYNCMFT;
        if let Some(gpu) = gpu {
            let card = gpu.about.AdapterLuid;
            let card = [card.LowPart.to_le_bytes(), card.HighPart.to_le_bytes()].concat();
            only.SetBlob(&MFT_ENUM_ADAPTER_LUID, &card)?;
            from = MFT_ENUM_FLAG_HARDWARE;
        }
        MFTEnum2(
            MFT_CATEGORY_VIDEO_ENCODER,
            from | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            Some(&output),
            &only,
            &mut found,
            &mut count,
        )?;
        let list = (0..count as usize)
            .filter_map(|i| found.add(i).read())
            .collect();
        CoTaskMemFree(Some(found.cast_const().cast()));
        Ok(list)
    }
}

pub fn name(encoder: &IMFActivate) -> String {
    let mut name = [0; 256];
    let mut length = 0;
    let read =
        unsafe { encoder.GetString(&MFT_FRIENDLY_NAME_Attribute, &mut name, Some(&mut length)) };
    read.map_or_else(
        |_| "an encoder without a name".into(),
        |()| String::from_utf16_lossy(&name[..length as usize]),
    )
}
