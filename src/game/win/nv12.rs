//! Pictures on the graphics card, and how shaders read them and draw into them.
use super::{gpu::Gpu, media};
use anyhow::{Context as _, Result};
use windows::Win32::{
    Graphics::{Direct3D::D3D_SRV_DIMENSION_TEXTURE2D, Direct3D11::*, Dxgi::Common::*},
    Media::MediaFoundation::IMFSample,
};

pub type View = ID3D11ShaderResourceView;
pub type Target = ID3D11RenderTargetView;

pub fn whole(width: u32, height: u32) -> D3D11_VIEWPORT {
    D3D11_VIEWPORT {
        Width: width as f32,
        Height: height as f32,
        MaxDepth: 1.,
        ..Default::default()
    }
}

/// A picture in the encoder's colours: brightness in full, colour at half size.
pub struct Nv12 {
    pub texture: ID3D11Texture2D,
    pub size: (u32, u32),
    pub views: (View, View),
    pub targets: (Target, Target),
}

impl Nv12 {
    pub fn new(gpu: &Gpu, size: (u32, u32)) -> Result<Self> {
        let bind = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        let texture = gpu.texture(size, DXGI_FORMAT_NV12, bind)?;
        let part = |format| view(gpu, &texture, format).zip(target(gpu, &texture, format));
        let (bright, colour) = part(DXGI_FORMAT_R8_UNORM)
            .zip(part(DXGI_FORMAT_R8G8_UNORM))
            .context("This card cannot draw the encoder's colours")?;
        Ok(Self {
            texture,
            size,
            views: (bright.0, colour.0),
            targets: (bright.1, colour.1),
        })
    }

    /// The picture in ordinary memory, by way of `staging`.
    pub fn read(&self, gpu: &Gpu, staging: &ID3D11Texture2D) -> Result<IMFSample> {
        let (width, height) = (self.size.0 as usize, self.size.1 as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            gpu.context.CopyResource(staging, &self.texture);
            gpu.context
                .Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let sample = media::sample(width * height * 3 / 2, |to| {
                for (row, to) in to.chunks_exact_mut(width).enumerate() {
                    let from = mapped
                        .pData
                        .cast::<u8>()
                        .add(row * mapped.RowPitch as usize);
                    to.copy_from_slice(std::slice::from_raw_parts(from, width));
                }
            });
            gpu.context.Unmap(staging, 0);
            sample
        }
    }
}

pub fn view(gpu: &Gpu, texture: &ID3D11Texture2D, format: DXGI_FORMAT) -> Option<View> {
    let mut desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D_SRV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    desc.Anonymous.Texture2D.MipLevels = 1;
    let mut made = None;
    unsafe {
        gpu.device
            .CreateShaderResourceView(texture, Some(&desc), Some(&mut made))
            .ok()?
    };
    made
}

pub fn target(gpu: &Gpu, texture: &ID3D11Texture2D, format: DXGI_FORMAT) -> Option<Target> {
    let desc = D3D11_RENDER_TARGET_VIEW_DESC {
        Format: format,
        ViewDimension: D3D11_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    let mut made = None;
    unsafe {
        gpu.device
            .CreateRenderTargetView(texture, Some(&desc), Some(&mut made))
            .ok()?
    };
    made
}
