//! What the encoders of this computer's graphics cards say, one by one.
use super::{BGRA, FULL, paint};
use crate::game::win::{convert::Convert, encode::Encoder, gpu::Gpu, list, media, nv12::Nv12};
use windows::Win32::{
    Graphics::Direct3D11::*,
    Media::MediaFoundation::{
        MFT_ENUM_ADAPTER_LUID, MFT_ENUM_HARDWARE_URL_Attribute, MFVideoFormat_H264,
    },
};

#[test]
#[ignore = "for a look at a new computer"]
fn every_card_with_every_encoder() {
    media::start().unwrap();
    let cards: Vec<_> = Gpu::all().unwrap();
    let cards: Vec<_> = cards.iter().filter_map(|a| Gpu::on(a).ok()).collect();
    for gpu in &cards {
        let (luid, flags) = (gpu.about.AdapterLuid, unsafe {
            gpu.device.GetCreationFlags()
        });
        println!(
            "\n{} {:x}:{:x}, made with flags {flags:x}, level {:x}, output count {}",
            gpu.name(),
            luid.HighPart,
            luid.LowPart,
            unsafe { gpu.device.GetFeatureLevel() }.0,
            crate::game::win::screen::outputs(&gpu.adapter).len(),
        );
        if !gpu.real() {
            continue;
        }
        for kind in list::encoders(Some(gpu), &MFVideoFormat_H264).unwrap() {
            let mut card = [0; 8];
            let mut url = [0; 256];
            unsafe {
                let _ = kind.GetBlob(&MFT_ENUM_ADAPTER_LUID, &mut card, None);
                let _ = kind.GetString(&MFT_ENUM_HARDWARE_URL_Attribute, &mut url, None);
            }
            let url = String::from_utf16_lossy(&url);
            println!(
                "  {} of {card:x?} {}",
                list::name(&kind),
                url.trim_matches('\0')
            );
            for other in cards.iter().filter(|c| c.real()) {
                let done = Encoder::new(other, &kind, FULL, 10_000_000).and_then(|mut encoder| {
                    let size = (FULL.width, FULL.height);
                    let there = Nv12::new(other, size)?;
                    let from = other.texture(size, BGRA, D3D11_BIND_SHADER_RESOURCE)?;
                    let pixels = paint(size, 0);
                    unsafe {
                        (other.context).UpdateSubresource(
                            &from,
                            0,
                            None,
                            pixels.as_ptr().cast(),
                            size.0 * 4,
                            0,
                        );
                    }
                    let view = crate::game::win::nv12::view(other, &from, BGRA).unwrap();
                    Convert::new(other)?.encode(other, &view, &there);
                    let mut sizes = Vec::new();
                    for _ in 0..5 {
                        let (data, key) = encoder.encode(other, &there, false)?;
                        sizes.push((data.len(), key));
                    }
                    Ok((sizes, encoder.settings.refused.clone()))
                });
                let to = other.about.AdapterLuid.LowPart;
                match done {
                    Ok(done) => println!("    on {to:x}: {done:?}"),
                    Err(e) => println!("    on {to:x}: {e:#}"),
                }
            }
        }
    }
}
