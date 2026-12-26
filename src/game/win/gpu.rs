//! The graphics card one side works with.
use anyhow::{Context as _, Result};
use windows::{
    Win32::Graphics::{
        Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP},
        Direct3D11::*,
        Dxgi::{Common::*, *},
    },
    core::Interface as _,
};

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub adapter: IDXGIAdapter1,
    pub about: DXGI_ADAPTER_DESC1,
}

impl Gpu {
    /// All graphics cards, Windows' own software one last.
    pub fn all() -> Result<Vec<IDXGIAdapter1>> {
        let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1()? };
        Ok((0..)
            .map_while(|i| unsafe { factory.EnumAdapters1(i).ok() })
            .collect())
    }

    /// The first real card, else software.
    pub fn first() -> Result<Self> {
        let real = Self::all()?
            .iter()
            .filter(|a| !software(a))
            .find_map(|a| Self::on(a).ok());
        real.map_or_else(|| Self::make(None, D3D_DRIVER_TYPE_WARP), Ok)
    }

    pub fn on(adapter: &IDXGIAdapter1) -> Result<Self> {
        Self::make(Some(adapter), D3D_DRIVER_TYPE_UNKNOWN)
    }

    fn make(adapter: Option<&IDXGIAdapter1>, kind: D3D_DRIVER_TYPE) -> Result<Self> {
        let adapter = adapter.map(|a| a.cast::<IDXGIAdapter>()).transpose()?;
        let create = |flags| unsafe {
            let (mut device, mut context) = (None, None);
            D3D11CreateDevice(
                adapter.as_ref(),
                kind,
                Default::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | flags,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
            windows::core::Result::Ok(device.zip(context))
        };
        // Software and some virtual cards have no video part.
        let made = create(D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
            .or_else(|_| create(D3D11_CREATE_DEVICE_FLAG(0)))
            .context("No Direct3D 11")?;
        let (device, context) = made.context("No Direct3D 11 device")?;
        unsafe {
            // Media Foundation works with the device from threads of its own.
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let dxgi: IDXGIDevice1 = device.cast()?;
            let _ = dxgi.SetMaximumFrameLatency(1);
            let adapter: IDXGIAdapter1 = dxgi.GetAdapter()?.cast()?;
            let about = adapter.GetDesc1()?;
            Ok(Self {
                device,
                context,
                adapter,
                about,
            })
        }
    }

    /// Before the programs on the screen, which may keep the card busy all the time.
    pub fn first_in_line(&self) {
        let device = self.device.cast::<IDXGIDevice>();
        let done = device.and_then(|d| unsafe { d.SetGPUThreadPriority(7) });
        if let Err(e) = done {
            eprintln!("Game mode: no priority on the graphics card: {e}");
        }
    }

    pub fn name(&self) -> String {
        name(&self.about)
    }

    pub fn real(&self) -> bool {
        !software(&self.adapter)
    }

    pub fn texture(
        &self,
        size: (u32, u32),
        format: DXGI_FORMAT,
        bind: D3D11_BIND_FLAG,
    ) -> Result<ID3D11Texture2D> {
        self.create(size, format, bind, D3D11_USAGE_DEFAULT, 0)
    }

    /// A texture whose bytes the processor reads (or writes, with `write`).
    pub fn staging(
        &self,
        size: (u32, u32),
        format: DXGI_FORMAT,
        write: bool,
    ) -> Result<ID3D11Texture2D> {
        let access = if write {
            D3D11_CPU_ACCESS_WRITE
        } else {
            D3D11_CPU_ACCESS_READ
        };
        let bind = D3D11_BIND_FLAG(0);
        self.create(size, format, bind, D3D11_USAGE_STAGING, access.0 as u32)
    }

    fn create(
        &self,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
        bind: D3D11_BIND_FLAG,
        usage: D3D11_USAGE,
        access: u32,
    ) -> Result<ID3D11Texture2D> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: usage,
            BindFlags: bind.0 as u32,
            CPUAccessFlags: access,
            MiscFlags: 0,
        };
        let mut made = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut made))? };
        made.context("No texture")
    }
}

/// The part of a texture that is the picture.
pub fn region((width, height): (u32, u32)) -> D3D11_BOX {
    D3D11_BOX {
        right: width,
        bottom: height,
        back: 1,
        ..Default::default()
    }
}

pub fn size(texture: &ID3D11Texture2D) -> (u32, u32) {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    (desc.Width, desc.Height)
}

pub fn name(about: &DXGI_ADAPTER_DESC1) -> String {
    let end = about.Description.iter().position(|c| *c == 0);
    String::from_utf16_lossy(&about.Description[..end.unwrap_or(128)])
}

/// Microsoft's renderer on the processor, under either of its names.
pub fn software(adapter: &IDXGIAdapter1) -> bool {
    unsafe { adapter.GetDesc1() }.is_ok_and(|about| {
        about.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0
            || (about.VendorId, about.DeviceId) == (0x1414, 0x8c)
    })
}
