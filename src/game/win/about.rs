//! What this computer has for game mode, in words.
use super::{
    decode::Decoder,
    gpu::{self, Gpu},
    list, media, screen,
};
use std::fmt::Write as _;
use windows::{
    Win32::{
        Graphics::Dxgi::IDXGIDevice,
        Media::MediaFoundation::{MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC},
        System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
    },
    core::{Interface as _, w},
};

fn build() -> String {
    let mut text = [0u16; 32];
    let mut length = 64;
    let read = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(text.as_mut_ptr().cast()),
            Some(&mut length),
        )
    };
    if read.is_err() {
        return "unknown".into();
    }
    String::from_utf16_lossy(&text[..(length as usize / 2).saturating_sub(1)])
}

fn encoders(out: &mut String, gpu: Option<&Gpu>) {
    for (name, format) in [
        ("H.264", MFVideoFormat_H264),
        ("HEVC", MFVideoFormat_HEVC),
        ("AV1", MFVideoFormat_AV1),
    ] {
        let found = list::encoders(gpu, &format).unwrap_or_default();
        let names: Vec<_> = found.iter().map(list::name).collect();
        let names = if names.is_empty() {
            "none".into()
        } else {
            names.join(", ")
        };
        let _ = writeln!(out, "  {name} encoder: {names}");
    }
}

pub fn text() -> String {
    let mut out = format!(
        "BreezeRDP {} game mode test, Windows build {}\n",
        env!("CARGO_PKG_VERSION"),
        build()
    );
    if let Err(e) = media::start() {
        let _ = writeln!(out, "{e:#}");
        return out;
    }
    let cards = Gpu::all().unwrap_or_default();
    for adapter in cards.iter().filter(|a| !gpu::software(a)) {
        let gpu = match Gpu::on(adapter) {
            Ok(gpu) => gpu,
            Err(e) => {
                let _ = writeln!(out, "\nA graphics card that does not start: {e:#}");
                continue;
            }
        };
        let driver = unsafe { adapter.CheckInterfaceSupport(&IDXGIDevice::IID) }.unwrap_or(0);
        let part = |at: u32| driver >> at & 0xffff;
        let _ = writeln!(
            out,
            "\n{} ({:04x}:{:04x}, driver {}.{}.{}.{})",
            gpu.name(),
            gpu.about.VendorId,
            gpu.about.DeviceId,
            part(48),
            part(32),
            part(16),
            part(0)
        );
        for (_, about) in screen::outputs(adapter) {
            let area = about.DesktopCoordinates;
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            let _ = writeln!(out, "  screen: {width}x{height}");
        }
        encoders(&mut out, Some(&gpu));
        let decoder = match Decoder::new(&gpu) {
            Ok(decoder) if decoder.card => "on the card".into(),
            Ok(_) => "on the processor".into(),
            Err(e) => format!("{e:#}"),
        };
        let _ = writeln!(out, "  H.264 decoder: {decoder}");
    }
    if cards.iter().all(gpu::software) {
        out += "\nNo graphics card that programs can use. The processor does everything.\n";
    }
    out += "\nWindows' own, on the processor\n";
    encoders(&mut out, None);
    out
}
