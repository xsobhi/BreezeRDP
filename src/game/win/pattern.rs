//! The self-test's own picture: many small shapes that move, so that the encoder
//! has real work, and a number in black and white fields to know it again by.
use super::{gpu::Gpu, nv12::Nv12};
use anyhow::Result;
use rand::{Rng, SeedableRng, rngs::StdRng};
use windows::Win32::Graphics::{Direct3D11::*, Dxgi::Common::*};

/// Side of a field, and how far the shapes move before they start over.
const FIELD: u32 = 32;
const ROOM: u32 = 512;

pub struct Pattern {
    size: (u32, u32),
    shapes: ID3D11Texture2D,
    pub frame: ID3D11Texture2D,
    pub number: u16,
}

fn shapes(width: usize, height: usize) -> Vec<u32> {
    let mut chance = StdRng::seed_from_u64(1);
    let mut pixels: Vec<u32> = (0..width * height)
        .map(|i| (((i % width * 200 / width) << 8) | (i / width * 200 / height)) as u32)
        .collect();
    for _ in 0..width * height / 2500 {
        let (w, h) = (chance.random_range(4..90), chance.random_range(2..40));
        let (left, top) = (
            chance.random_range(0..width - w),
            chance.random_range(0..height - h),
        );
        let colour: u32 = chance.random_range(0..1 << 24);
        // Plain, or rough like grass and stone.
        let rough = chance.random_bool(0.3);
        for pixel in (pixels.chunks_exact_mut(width).skip(top).take(h))
            .flat_map(|row| &mut row[left..left + w])
        {
            let grain: u32 = if rough { chance.random() } else { 0 };
            *pixel = colour ^ grain & 0x1f_1f1f;
        }
    }
    pixels
}

impl Pattern {
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let format = DXGI_FORMAT_B8G8R8A8_UNORM;
        let (width, height) = (size.0 + ROOM, size.1 + ROOM);
        let large = gpu.texture((width, height), format, D3D11_BIND_SHADER_RESOURCE)?;
        let pixels = shapes(width as usize, height as usize);
        unsafe {
            let from = pixels.as_ptr().cast();
            (gpu.context).UpdateSubresource(&large, 0, None, from, width * 4, 0);
        }
        Ok(Self {
            size,
            shapes: large,
            frame: gpu.texture(size, format, D3D11_BIND_SHADER_RESOURCE)?,
            number: 0,
        })
    }

    /// The next picture, in `frame`.
    pub fn draw(&mut self, gpu: &Gpu) {
        self.number = self.number.wrapping_add(1);
        let (width, height) = self.size;
        let along = u32::from(self.number) * 6 % (2 * ROOM);
        let left = along.min(2 * ROOM - along);
        let part = D3D11_BOX {
            left,
            top: left / 2,
            right: left + width,
            bottom: left / 2 + height,
            front: 0,
            back: 1,
        };
        // The number, and the same turned over: 32 fields.
        let bits = u32::from(self.number) | u32::from(!self.number) << 16;
        let row = (0..32 * FIELD).map(|x| {
            if bits >> (x / FIELD) & 1 == 1 {
                0xff_ffff
            } else {
                0
            }
        });
        let row: Vec<u32> = row.collect();
        let place = D3D11_BOX {
            right: 32 * FIELD,
            bottom: FIELD,
            back: 1,
            ..Default::default()
        };
        // Somewhere always comes up what was not there before.
        let (across, down) = (width / 5, height / 5);
        let piece = u32::from(self.number).wrapping_mul(0x9e37_79b9);
        let (from_left, from_top) = (piece % width, (piece >> 16) % height);
        let new = D3D11_BOX {
            left: from_left,
            top: from_top,
            right: from_left + across,
            bottom: from_top + down,
            front: 0,
            back: 1,
        };
        unsafe {
            let (context, frame, from) = (&gpu.context, &self.frame, &self.shapes);
            context.CopySubresourceRegion(frame, 0, 0, 0, 0, from, 0, Some(&part));
            let (x, y) = (across * 2, down * 2);
            context.CopySubresourceRegion(frame, 0, x, y, 0, from, 0, Some(&new));
            let fields = row.repeat(FIELD as usize);
            let from = fields.as_ptr().cast();
            context.UpdateSubresource(frame, 0, Some(&place), from, 32 * FIELD * 4, 0);
        }
    }
}

/// Reads the number from a picture that was `width` wide before it was encoded.
pub struct Reader {
    line: ID3D11Texture2D,
    width: u32,
}

impl Reader {
    pub fn new(gpu: &Gpu, width: u32) -> Result<Self> {
        Ok(Self {
            line: gpu.staging((32 * FIELD, 2), DXGI_FORMAT_NV12, false)?,
            width,
        })
    }

    /// None: the fields do not make sense, the picture is damaged.
    pub fn number(&self, gpu: &Gpu, picture: &Nv12) -> Result<Option<u16>> {
        let small = |value: u32| value * picture.size.0 / self.width;
        let top = small(FIELD / 2) & !1;
        let part = D3D11_BOX {
            left: 0,
            top,
            right: small(32 * FIELD) & !1,
            bottom: top + 2,
            front: 0,
            back: 1,
        };
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let mut bits = 0u32;
        unsafe {
            let (context, from) = (&gpu.context, &picture.texture);
            context.CopySubresourceRegion(&self.line, 0, 0, 0, 0, from, 0, Some(&part));
            context.Map(&self.line, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let line = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), (32 * FIELD) as usize);
            for bit in 0..32 {
                let light = line[small(bit * FIELD + FIELD / 2) as usize];
                bits |= u32::from(light > 128) << bit;
            }
            context.Unmap(&self.line, 0);
        }
        let number = bits as u16;
        Ok((!number == (bits >> 16) as u16).then_some(number))
    }
}
