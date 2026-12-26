//! One picture at a time, on whatever this computer has; without a graphics
//! card on the processor.
mod afar;
mod cards;
mod input;
mod marks;
mod sound;
mod viewer;
mod way;
mod window;

pub use way::camera;

use super::{
    convert::Convert,
    decode::Decoder,
    encode::Encoder,
    gpu::Gpu,
    list, media,
    nv12::{Nv12, target, view, whole},
    pattern::{Pattern, Reader},
};
use crate::game::{Codec, size::Size};
use windows::Win32::{
    Graphics::{
        Direct3D11::*,
        Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM},
    },
    Media::MediaFoundation::IMFActivate,
};

const BGRA: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;
const FULL: Size = Size {
    width: 1920,
    height: 1080,
    fps: 60,
};

fn encoder(gpu: &Gpu) -> (Codec, IMFActivate) {
    let found = list::encoders(gpu.real().then_some(gpu), Codec::H264).unwrap();
    (Codec::H264, found.into_iter().next().unwrap())
}

/// Smooth colours with a sharp square that moves.
fn paint((width, height): (u32, u32), number: u32) -> Vec<u8> {
    let left = number * 8 % (width - 64);
    let colour = |x: u32, y: u32| {
        if (left..left + 64).contains(&x) && (100..164).contains(&y) {
            [0, 0, 255, 255]
        } else {
            [(x * 255 / width) as u8, (y * 255 / height) as u8, 128, 255]
        }
    };
    (0..height)
        .flat_map(|y| (0..width).flat_map(move |x| colour(x, y)))
        .collect()
}

fn read(gpu: &Gpu, texture: &ID3D11Texture2D) -> Vec<u8> {
    let (width, height) = super::gpu::size(texture);
    let staging = gpu.staging((width, height), BGRA, false).unwrap();
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    let mut bytes = Vec::new();
    unsafe {
        let context = &gpu.context;
        context.CopyResource(&staging, texture);
        (context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))).unwrap();
        for y in 0..height as usize {
            let row = mapped.pData.cast::<u8>().add(y * mapped.RowPitch as usize);
            bytes.extend(std::slice::from_raw_parts(row, width as usize * 4));
        }
        context.Unmap(&staging, 0);
    }
    bytes
}

#[test]
fn colours_survive_the_whole_way() {
    media::start().unwrap();
    let gpu = Gpu::first().unwrap();
    let full = (FULL.width, FULL.height);
    let convert = Convert::new(&gpu).unwrap();
    let source = (gpu.texture(full, BGRA, D3D11_BIND_SHADER_RESOURCE)).unwrap();
    let from = view(&gpu, &source, BGRA).unwrap();
    let shown = gpu.texture(full, BGRA, D3D11_BIND_RENDER_TARGET).unwrap();
    let to = target(&gpu, &shown, BGRA).unwrap();
    // 1080 is not a multiple of 16: the encoder fills it up, and that must not show.
    for (width, height) in [full, (1280, 720)] {
        let size = Size {
            width,
            height,
            ..FULL
        };
        let there = Nv12::new(&gpu, (width, height)).unwrap();
        let back = Nv12::new(&gpu, (width, height)).unwrap();
        let mut encoder = Encoder::new(&gpu, &encoder(&gpu), size, 20_000_000).unwrap();
        let mut decoder = Decoder::new(&gpu, Codec::H264).unwrap();
        for number in 0..12 {
            let picture = paint(full, number);
            unsafe {
                let bytes = picture.as_ptr().cast();
                (gpu.context).UpdateSubresource(&source, 0, None, bytes, full.0 * 4, 0);
            }
            convert.encode(&gpu, &from, &there);
            let asked = number % 6 == 0;
            let (data, key) = encoder.encode(&gpu, &there, asked).unwrap();
            assert_eq!(key, asked, "picture {number}");
            decoder.decode(&gpu, &data, &back).unwrap();
            convert.screen(&gpu, &back, &to, whole(full.0, full.1));
            let result = read(&gpu, &shown);
            let off = |from: usize| {
                let pairs = picture[from..].iter().zip(&result[from..]);
                let sum: u64 = pairs.map(|(a, b)| u64::from(a.abs_diff(*b))).sum();
                sum as f64 / (picture.len() - from) as f64
            };
            let last_row = picture.len() - full.0 as usize * 4;
            assert!(off(0) < 1.5, "picture {number} is off by {}", off(0));
            assert!(off(last_row) < 3., "the last row by {}", off(last_row));
        }
    }
}

#[test]
fn the_encoder_keeps_to_its_bits() {
    media::start().unwrap();
    let gpu = Gpu::first().unwrap();
    let convert = Convert::new(&gpu).unwrap();
    let mut pattern = Pattern::new(&gpu, (FULL.width, FULL.height)).unwrap();
    let from = view(&gpu, &pattern.frame, BGRA).unwrap();
    let there = Nv12::new(&gpu, (960, 540)).unwrap();
    let size = Size {
        width: 960,
        height: 540,
        ..FULL
    };
    let mut encoder = Encoder::new(&gpu, &encoder(&gpu), size, 2_700_000).unwrap();
    let mut rate = |encoder: &mut Encoder| {
        let mut bytes = 0;
        for number in 0..120 {
            pattern.draw(&gpu);
            convert.encode(&gpu, &from, &there);
            let (data, _) = encoder.encode(&gpu, &there, false).unwrap();
            bytes += if number >= 60 { data.len() } else { 0 };
        }
        bytes as f64 * 8.
    };
    let before = rate(&mut encoder);
    assert!(encoder.follow(1_600_000));
    let after = rate(&mut encoder);
    assert!(before < 2_700_000. * 1.2, "{before}");
    assert!(after < 1_600_000. * 1.3, "{after}");
}

#[test]
fn the_test_picture_is_known_again() {
    let gpu = Gpu::first().unwrap();
    let convert = Convert::new(&gpu).unwrap();
    let mut pattern = Pattern::new(&gpu, (FULL.width, FULL.height)).unwrap();
    let from = view(&gpu, &pattern.frame, BGRA).unwrap();
    let reader = Reader::new(&gpu, FULL.width).unwrap();
    for size in [(1920, 1080), (1280, 720), (960, 540)] {
        let there = Nv12::new(&gpu, size).unwrap();
        assert_eq!(
            reader.number(&gpu, &there).unwrap(),
            None,
            "a black picture"
        );
        for number in [1, 0x5555, 0xfffe] {
            pattern.number = number - 1;
            pattern.draw(&gpu);
            convert.encode(&gpu, &from, &there);
            assert_eq!(reader.number(&gpu, &there).unwrap(), Some(number));
        }
    }
}
