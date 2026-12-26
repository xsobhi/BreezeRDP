//! Into the window with as little delay as Windows allows: a swap chain that
//! hands over whole pictures and replaces one that was not shown yet.
use super::{
    convert::Convert,
    gpu::Gpu,
    nv12::{Nv12, Target, target, whole},
    window,
};
use anyhow::{Context as _, Result};
use windows::{
    Win32::{
        Foundation::HWND,
        Graphics::{
            Direct3D11::*,
            Dxgi::{Common::*, *},
        },
    },
    core::Interface as _,
};

/// Something small on top of the picture, 0xRRGGBB.
#[derive(Clone, Default, PartialEq)]
pub struct Label {
    pub at: (u32, u32),
    pub width: u32,
    pub pixels: Vec<u32>,
}

pub struct Show {
    chain: IDXGISwapChain1,
    window: HWND,
    size: (u32, u32),
    flags: DXGI_SWAP_CHAIN_FLAG,
    /// Wait for this many pictures of the monitor. 0: do not wait.
    pub every: u32,
    target: Option<(ID3D11Texture2D, Target)>,
}

impl Show {
    pub fn new(gpu: &Gpu, window: HWND) -> Result<Self> {
        unsafe {
            let factory: IDXGIFactory2 = gpu.adapter.GetParent()?;
            let mut tearing = 0u32;
            // Without waiting for the monitor, where it can do that.
            let asked = factory.cast::<IDXGIFactory5>().and_then(|factory| {
                factory.CheckFeatureSupport(
                    DXGI_FEATURE_PRESENT_ALLOW_TEARING,
                    (&raw mut tearing).cast(),
                    4,
                )
            });
            let flags = if asked.is_ok() && tearing != 0 {
                DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING
            } else {
                DXGI_SWAP_CHAIN_FLAG(0)
            };
            let desc = DXGI_SWAP_CHAIN_DESC1 {
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                Scaling: DXGI_SCALING_NONE,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                AlphaMode: DXGI_ALPHA_MODE_IGNORE,
                Flags: flags.0 as u32,
                ..Default::default()
            };
            let chain = factory.CreateSwapChainForHwnd(&gpu.device, window, &desc, None, None)?;
            let _ = factory.MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER);
            Ok(Self {
                chain,
                window,
                size: (0, 0),
                flags,
                every: 0,
                target: None,
            })
        }
    }

    /// False: there is no room to draw into, as in a minimized window.
    fn fit(&mut self, gpu: &Gpu) -> Result<bool> {
        let size = window::size(self.window);
        if size.0 == 0 || size.1 == 0 {
            return Ok(false);
        }
        if size != self.size {
            self.target = None;
            unsafe {
                gpu.context.ClearState();
                self.chain
                    .ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, self.flags)?;
            }
            self.size = size;
        }
        if self.target.is_none() {
            let texture: ID3D11Texture2D = unsafe { self.chain.GetBuffer(0)? };
            let made = target(gpu, &texture, DXGI_FORMAT_B8G8R8A8_UNORM);
            self.target = Some((texture, made.context("Cannot draw into the window")?));
        }
        Ok(true)
    }

    /// `place`: where in a window of this size the picture goes.
    pub fn picture(
        &mut self,
        gpu: &Gpu,
        convert: &Convert,
        picture: &Nv12,
        place: impl Fn((u32, u32)) -> [u32; 4],
        labels: &[Label],
    ) -> Result<()> {
        if !self.fit(gpu)? {
            return Ok(());
        }
        let Some((texture, to)) = &self.target else {
            return Ok(());
        };
        let [left, top, width, height] = place(self.size);
        let mut at = whole(width, height);
        (at.TopLeftX, at.TopLeftY) = (left as f32, top as f32);
        unsafe { gpu.context.ClearRenderTargetView(to, &[0., 0., 0., 1.]) };
        convert.screen(gpu, picture, to, at);
        for label in labels {
            self.label(gpu, texture, label);
        }
        self.present()
    }

    /// The same with colours as they are, for the self-test's own picture.
    pub fn copy(&mut self, gpu: &Gpu, from: &ID3D11Texture2D) -> Result<()> {
        if self.fit(gpu)?
            && let Some((texture, _)) = &self.target
        {
            unsafe { gpu.context.CopyResource(texture, from) };
            self.present()?;
        }
        Ok(())
    }

    fn label(&self, gpu: &Gpu, texture: &ID3D11Texture2D, label: &Label) {
        let rows = label.pixels.len() as u32 / label.width.max(1);
        let ((left, top), (width, height)) = (label.at, self.size);
        let (right, bottom) = ((left + label.width).min(width), (top + rows).min(height));
        if left >= right || top >= bottom {
            return;
        }
        let part = D3D11_BOX {
            left,
            top,
            right,
            bottom,
            front: 0,
            back: 1,
        };
        let pixels = label.pixels.as_ptr().cast();
        unsafe {
            gpu.context
                .UpdateSubresource(texture, 0, Some(&part), pixels, label.width * 4, 0);
        }
    }

    fn present(&self) -> Result<()> {
        let tear = if self.every == 0 && self.flags == DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING {
            DXGI_PRESENT_ALLOW_TEARING
        } else {
            DXGI_PRESENT(0)
        };
        unsafe { self.chain.Present(self.every, tear).ok()? };
        Ok(())
    }
}
