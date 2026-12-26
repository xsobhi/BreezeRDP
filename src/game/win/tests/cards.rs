//! What the encoders of this computer's graphics cards say, one by one.
use super::{BGRA, FULL, paint};
use crate::game::{
    Codec,
    run::Fine,
    win::{
        convert::Convert,
        encode::Encoder,
        gpu::Gpu,
        list, media,
        now::now,
        nv12::{Nv12, view},
        pattern::Pattern,
        window,
    },
};
use std::time::{Duration, Instant};
use windows::Win32::{
    Graphics::Direct3D11::*,
    Media::MediaFoundation::{MFT_ENUM_ADAPTER_LUID, MFT_ENUM_HARDWARE_URL_Attribute},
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
        let all = Codec::ALL.into_iter().flat_map(|codec| {
            let found = list::encoders(Some(gpu), codec).unwrap();
            found.into_iter().map(move |kind| (codec, kind))
        });
        for kind in all {
            let mut card = [0; 8];
            let mut url = [0; 256];
            unsafe {
                let _ = kind.1.GetBlob(&MFT_ENUM_ADAPTER_LUID, &mut card, None);
                let _ = kind
                    .1
                    .GetString(&MFT_ENUM_HARDWARE_URL_Attribute, &mut url, None);
            }
            let url = String::from_utf16_lossy(&url);
            println!(
                "  {} of {card:x?} {}",
                list::name(&kind.1),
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
                    let from = view(other, &from, BGRA).unwrap();
                    Convert::new(other)?.encode(other, &from, &there);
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

/// Bits per second asked for while they run, and what comes. The size stays below
/// what the picture could use.
#[test]
#[ignore = "for a look at a new computer"]
fn every_encoder_follows_its_bits() {
    let _fast = Fine::new();
    media::start().unwrap();
    let gpu = Gpu::first().unwrap();
    let size = (FULL.width, FULL.height);
    let convert = Convert::new(&gpu).unwrap();
    let mut pattern = Pattern::new(&gpu, size).unwrap();
    let from = view(&gpu, &pattern.frame, BGRA).unwrap();
    let there = Nv12::new(&gpu, size).unwrap();
    for codec in Codec::ALL {
        for kind in list::encoders(Some(&gpu), codec).unwrap() {
            println!("{}", list::name(&kind));
            let Ok(mut encoder) = Encoder::new(&gpu, &(codec, kind), FULL, 8_000_000) else {
                println!("  does not start");
                continue;
            };
            for asked in [8, 20, 4, 12] {
                let said = encoder.follow(asked * 1_000_000);
                let (mut bytes, mut times) = (0, Vec::new());
                for number in 0..120 {
                    pattern.draw(&gpu);
                    convert.encode(&gpu, &from, &there);
                    let start = Instant::now();
                    let (data, _) = encoder.encode(&gpu, &there, false).unwrap();
                    bytes += if number >= 60 { data.len() } else { 0 };
                    times.push(start.elapsed().as_secs_f64() * 1e3);
                }
                let came = bytes as f64 * 8e-6;
                let usual = times[60..].iter().sum::<f64>() / 60.;
                println!(
                    "  {asked} Mbit/s asked, {came:.1} came, {said}; first pictures {:.1?} ms, later {usual:.1}",
                    &times[..4]
                );
            }
        }
    }
}

/// Handles of this process while encoders come and go, as they do when the size
/// changes. Intel's keeps three of each, however it is ended.
#[test]
#[ignore = "for a look at a new computer"]
fn encoders_that_go_leave_nothing_open() {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
    media::start().unwrap();
    let gpu = Gpu::first().unwrap();
    let there = Nv12::new(&gpu, (FULL.width, FULL.height)).unwrap();
    for kind in list::encoders(Some(&gpu), Codec::H264).unwrap() {
        let kind = (Codec::H264, kind);
        let count = |_| {
            for _ in 0..5 {
                let mut encoder = Encoder::new(&gpu, &kind, FULL, 8_000_000).unwrap();
                encoder.encode(&gpu, &there, false).unwrap();
            }
            std::thread::sleep(Duration::from_millis(300));
            let mut open = 0;
            unsafe { GetProcessHandleCount(GetCurrentProcess(), &mut open) }.unwrap();
            open
        };
        println!("{}: {:?}", list::name(&kind.1), [0; 5].map(count));
    }
}

/// What Windows says about full screens, before, during and after one.
#[test]
#[ignore = "by hand, covers the screen"]
fn a_full_screen_is_noticed() {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let look = |what: &str| {
        for _ in 0..4 {
            window::pump();
            std::thread::sleep(Duration::from_secs(1));
            let now = now();
            println!("{what}: open {}, full {}", now.open, now.full);
        }
    };
    look("before");
    let size = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let screen = window::make(None, [0, 0, size.0, size.1]).unwrap();
    unsafe {
        let _ = ShowWindow(screen, SW_SHOW);
        println!("in front: {}", SetForegroundWindow(screen).as_bool());
    }
    look("during");
    unsafe { DestroyWindow(screen).unwrap() };
    look("after");
}
