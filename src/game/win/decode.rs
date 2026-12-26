//! H.264 to a picture, on the graphics card if it can, with Windows' decoder.
use super::{
    gpu::{Gpu, region},
    media::{self, Output, Share, two},
    nv12::Nv12,
};
use anyhow::{Context as _, Result, bail, ensure};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_NV12},
        Media::MediaFoundation::*,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::Interface as _,
};

/// Decoders on the card may hand a picture out a moment later.
const PATIENCE: Duration = Duration::from_millis(100);

pub struct Decoder {
    transform: IMFTransform,
    /// The card decodes.
    pub card: bool,
    /// Bytes per line and lines of its pictures in memory, with the filling.
    layout: (usize, usize),
    staging: Option<ID3D11Texture2D>,
    count: i64,
}

impl Decoder {
    pub fn new(gpu: &Gpu) -> Result<Self> {
        let mut decoder = Self::make(gpu, gpu.real());
        if gpu.real() && decoder.is_err() {
            decoder = Self::make(gpu, false);
        }
        decoder
    }

    fn make(gpu: &Gpu, card: bool) -> Result<Self> {
        unsafe {
            let transform: IMFTransform =
                CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)?;
            let about = transform.GetAttributes()?;
            about.SetUINT32(&MF_LOW_LATENCY, 1)?;
            if card {
                Share::new(gpu)?.with(&transform)?;
                // What comes out must be usable by a shader.
                if let Ok(output) = transform.GetOutputStreamAttributes(0) {
                    let use_as = D3D11_BIND_DECODER | D3D11_BIND_SHADER_RESOURCE;
                    let _ = output.SetUINT32(&MF_SA_D3D11_BINDFLAGS, use_as.0 as u32);
                }
            }
            let input = media::video(&MFVideoFormat_H264)?;
            input.SetUINT64(&MF_MT_FRAME_SIZE, two(1920, 1080))?;
            transform.SetInputType(0, &input, 0)?;
            let mut decoder = Self {
                transform,
                card,
                layout: (0, 0),
                staging: None,
                count: 0,
            };
            decoder.choose()?;
            for message in [
                MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
                MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            ] {
                decoder.transform.ProcessMessage(message, 0)?;
            }
            Ok(decoder)
        }
    }

    fn choose(&mut self) -> Result<()> {
        for index in 0.. {
            unsafe {
                let kind = self.transform.GetOutputAvailableType(0, index)?;
                if kind.GetGUID(&MF_MT_SUBTYPE)? != MFVideoFormat_NV12 {
                    continue;
                }
                self.transform.SetOutputType(0, &kind, 0)?;
                let size = kind.GetUINT64(&MF_MT_FRAME_SIZE)?;
                let stride = kind.GetUINT32(&MF_MT_DEFAULT_STRIDE).unwrap_or_default();
                let line = (stride as usize).max((size >> 32) as usize);
                self.layout = (line, size as u32 as usize);
                return Ok(());
            }
        }
        unreachable!()
    }

    /// Puts the picture into `to`, which has the size the host says.
    pub fn decode(&mut self, gpu: &Gpu, data: &[u8], to: &Nv12) -> Result<()> {
        let sample = media::sample(data.len(), |to| to.copy_from_slice(data))?;
        unsafe {
            sample.SetSampleTime(self.count * 100_000)?;
            sample.SetSampleDuration(100_000)?;
            self.count += 1;
            self.transform.ProcessInput(0, &sample, 0)?;
        }
        let start = Instant::now();
        let mut picture = None;
        loop {
            match media::output(&self.transform)? {
                Output::Sample(sample) => picture = Some(sample),
                Output::Changed => self.choose()?,
                Output::Nothing if picture.is_some() => break,
                Output::Nothing if start.elapsed() > PATIENCE => bail!("No picture came out"),
                Output::Nothing => std::thread::sleep(Duration::from_micros(200)),
            }
        }
        self.copy(gpu, &picture.context("No picture")?, to)
    }

    fn copy(&mut self, gpu: &Gpu, from: &IMFSample, to: &Nv12) -> Result<()> {
        let part = region(to.size);
        if self.card {
            unsafe {
                let buffer: IMFDXGIBuffer = from.GetBufferByIndex(0)?.cast()?;
                let mut texture = None::<ID3D11Texture2D>;
                let found = (&raw mut texture).cast();
                buffer.GetResource(&ID3D11Texture2D::IID, found)?;
                let texture = texture.context("No texture")?;
                let index = buffer.GetSubresourceIndex()?;
                gpu.context.CopySubresourceRegion(
                    &to.texture,
                    0,
                    0,
                    0,
                    0,
                    &texture,
                    index,
                    Some(&part),
                );
            }
            return Ok(());
        }
        let staging = match self.staging.take() {
            Some(texture) if super::gpu::size(&texture) == to.size => texture,
            _ => gpu.staging(to.size, DXGI_FORMAT_NV12, true)?,
        };
        let ((width, height), (line, lines)) = (to.size, self.layout);
        let (width, height) = (width as usize, height as usize);
        media::bytes(from, |from| -> Result<()> {
            ensure!(
                width <= line && height <= lines && from.len() >= line * lines * 3 / 2,
                "The picture has another size"
            );
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            unsafe {
                gpu.context
                    .Map(&staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))?;
                let rows = (0..height).chain(lines..lines + height / 2);
                for (row, from_row) in rows.enumerate() {
                    let to = mapped
                        .pData
                        .cast::<u8>()
                        .add(row * mapped.RowPitch as usize);
                    to.copy_from_nonoverlapping(from[from_row * line..].as_ptr(), width);
                }
                gpu.context.Unmap(&staging, 0);
                gpu.context.CopyResource(&to.texture, &staging);
            }
            Ok(())
        })??;
        self.staging = Some(staging);
        Ok(())
    }
}
