//! Which video formats this computer decodes on its graphics card.
use super::{decode::Decoder, gpu::Gpu, media};
use crate::game::Codec;
use std::sync::{
    LazyLock,
    atomic::{AtomicU8, Ordering::Relaxed},
};
use windows::{
    Win32::Graphics::{
        Direct3D11::{
            D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0, D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
            ID3D11VideoDevice,
        },
        Dxgi::Common::DXGI_FORMAT_NV12,
    },
    core::Interface as _,
};

/// Those that promised more than they did, until the program ends.
static REFUSED: AtomicU8 = AtomicU8::new(0);
static FOUND: LazyLock<u8> = LazyLock::new(|| find().unwrap_or(0));

/// For the question to the host. The first time takes a moment.
pub fn formats() -> u8 {
    // Windows' own decoder is always there for this one.
    Codec::H264 as u8 | *FOUND & !REFUSED.load(Relaxed)
}

/// Not this format again. False: there is no other.
pub fn refuse(codec: Codec) -> bool {
    REFUSED.fetch_or(codec as u8, Relaxed);
    codec != Codec::H264
}

fn find() -> anyhow::Result<u8> {
    media::start()?;
    let gpu = Gpu::first()?;
    let device: ID3D11VideoDevice = gpu.device.cast()?;
    let works = |codec: &Codec| {
        let profile = match codec {
            Codec::Hevc => D3D11_DECODER_PROFILE_HEVC_VLD_MAIN,
            Codec::Av1 => D3D11_DECODER_PROFILE_AV1_VLD_PROFILE0,
            Codec::H264 => return true,
        };
        // Windows' decoder would do it on the processor without a word.
        unsafe { device.CheckVideoDecoderFormat(&profile, DXGI_FORMAT_NV12) }
            .is_ok_and(|yes| yes.as_bool())
            && Decoder::new(&gpu, *codec).is_ok_and(|decoder| decoder.card)
    };
    let found = Codec::ALL.iter().filter(|codec| works(codec));
    Ok(found.fold(0, |all, codec| all | *codec as u8))
}
