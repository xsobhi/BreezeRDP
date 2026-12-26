//! The encoders and decoders this computer has.
use super::gpu::Gpu;
use crate::game::Codec;
use anyhow::{Context as _, Result};
use windows::{
    Win32::{
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
    },
    core::GUID,
};

pub fn format(codec: Codec) -> GUID {
    match codec {
        Codec::H264 => MFVideoFormat_H264,
        Codec::Hevc => MFVideoFormat_HEVC,
        Codec::Av1 => MFVideoFormat_AV1,
    }
}

/// Those of the graphics card in `gpu`, best first. Windows' own on the processor
/// if `gpu` is None.
pub fn encoders(gpu: Option<&Gpu>, codec: Codec) -> Result<Vec<IMFActivate>> {
    let kind = |format: &GUID| MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: *format,
    };
    let (input, output) = (kind(&MFVideoFormat_NV12), kind(&format(codec)));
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
        Ok(take(found, count))
    }
}

/// Windows' decoder for this format. All but the one for H.264 come from its store,
/// and most computers have them.
pub fn decoder(codec: Codec) -> Result<IMFTransform> {
    if codec == Codec::H264 {
        let made = unsafe { CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER) };
        return Ok(made?);
    }
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: format(codec),
    };
    let (mut found, mut count) = (std::ptr::null_mut(), 0);
    unsafe {
        MFTEnumEx(
            MFT_CATEGORY_VIDEO_DECODER,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
            Some(&input),
            None,
            &mut found,
            &mut count,
        )?;
        let first = take(found, count).into_iter().next();
        let first = first.with_context(|| format!("No {} decoder", codec.name()))?;
        Ok(first.ActivateObject()?)
    }
}

/// The list that Windows made for us.
unsafe fn take(found: *mut Option<IMFActivate>, count: u32) -> Vec<IMFActivate> {
    unsafe {
        let list = (0..count as usize).filter_map(|i| found.add(i).read());
        let list = list.collect();
        CoTaskMemFree(Some(found.cast_const().cast()));
        list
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
