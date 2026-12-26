//! H.264 from the graphics card through Media Foundation, or from Windows'
//! own encoder on the processor. One picture in, its data out, nothing kept back.
use super::{
    events::Events,
    gpu::Gpu,
    kinds::kinds,
    media::{self, Output, Share},
    nv12::Nv12,
    settings::Settings,
};
use crate::game::size::Size;
use anyhow::{Context as _, Result, bail, ensure};
use windows::{
    Win32::{
        Graphics::{Direct3D11::*, Dxgi::Common::DXGI_FORMAT_NV12},
        Media::MediaFoundation::*,
    },
    core::Interface as _,
};

pub struct Encoder {
    pub settings: Settings,
    kind: IMFActivate,
    transform: IMFTransform,
    /// The encoders of graphics cards say when they want or have something.
    events: Option<Events>,
    /// For the encoder on the processor.
    staging: Option<ID3D11Texture2D>,
    count: i64,
    /// Size and settings of the pictures, for key pictures that come without.
    head: Vec<u8>,
}

impl Encoder {
    pub fn new(gpu: &Gpu, kind: &IMFActivate, size: Size, bitrate: u32) -> Result<Self> {
        unsafe {
            let transform: IMFTransform = kind.ActivateObject().context("It does not start")?;
            let about = transform.GetAttributes().ok();
            let is = |key| about.as_ref().and_then(|a| a.GetUINT32(key).ok()) == Some(1);
            let mut events = None;
            if is(&MF_TRANSFORM_ASYNC) {
                let about = about.as_ref().context("No attributes")?;
                about
                    .SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
                    .context("Unlock")?;
                events = Some(Events::of(&transform)?);
                Share::new(gpu)?.with(&transform)?;
            }
            let mut encoder = Self {
                settings: Settings {
                    api: transform.cast()?,
                    size,
                    bitrate,
                    refused: Default::default(),
                },
                kind: kind.clone(),
                transform,
                staging: None,
                events,
                count: 0,
                head: Vec::new(),
            };
            if encoder.events.is_none() {
                let size = (size.width, size.height);
                encoder.staging = Some(gpu.staging(size, DXGI_FORMAT_NV12, false)?);
            }
            encoder.prepare()?;
            Ok(encoder)
        }
    }

    fn prepare(&mut self) -> Result<()> {
        self.settings.first();
        if self.events.is_none() {
            self.settings.effort();
        }
        unsafe {
            (self.transform)
                .SetOutputType(0, &self.settings.output()?, 0)
                .context("Output format")?;
            (self.transform)
                .SetInputType(0, &self.settings.input()?, 0)
                .context("Input format")?;
            // Setting the formats puts these back on some.
            self.settings.bitrate();
            for message in [
                MFT_MESSAGE_NOTIFY_BEGIN_STREAMING,
                MFT_MESSAGE_NOTIFY_START_OF_STREAM,
            ] {
                (self.transform)
                    .ProcessMessage(message, 0)
                    .context("Start")?;
            }
        }
        self.read_head();
        Ok(())
    }

    /// False: this encoder cannot change it on the way.
    pub fn follow(&mut self, bitrate: u32) -> bool {
        // Each change costs some encoders a little quality.
        let now = &mut self.settings.bitrate;
        if bitrate.abs_diff(*now) <= *now / 30 {
            return true;
        }
        *now = bitrate;
        self.settings.bitrate()
    }

    fn read_head(&mut self) {
        unsafe {
            let kind = self.transform.GetOutputCurrentType(0);
            let mut head = vec![0; 1024];
            let mut length = 0;
            let read = kind
                .and_then(|k| k.GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut head, Some(&mut length)));
            if read.is_ok() && length > 0 {
                head.truncate(length as usize);
                self.head = head;
            }
        }
    }

    fn sample(&self, gpu: &Gpu, picture: &Nv12) -> Result<IMFSample> {
        let Some(staging) = &self.staging else {
            return unsafe {
                let texture = &picture.texture;
                let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, texture, 0, false)?;
                buffer.SetCurrentLength(buffer.cast::<IMF2DBuffer>()?.GetContiguousLength()?)?;
                media::around(&buffer)
            };
        };
        let Size { width, height, .. } = self.settings.size;
        let (width, height) = (width as usize, height as usize);
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        unsafe {
            gpu.context.CopyResource(staging, &picture.texture);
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

    /// The data of this picture, and whether it is a key picture.
    pub fn encode(&mut self, gpu: &Gpu, picture: &Nv12, key: bool) -> Result<(Vec<u8>, bool)> {
        let Size { width, height, fps } = self.settings.size;
        ensure!(picture.size == (width, height), "A picture of another size");
        if key {
            self.settings.key();
        }
        let sample = self.sample(gpu, picture)?;
        let long = 10_000_000 / i64::from(fps.max(1));
        unsafe {
            sample.SetSampleTime(self.count * long)?;
            sample.SetSampleDuration(long)?;
            self.count += 1;
            self.events.as_mut().map_or(Ok(()), Events::wants)?;
            (self.transform)
                .ProcessInput(0, &sample, 0)
                .context("It does not take the picture")?;
        }
        loop {
            self.events.as_mut().map_or(Ok(()), Events::has)?;
            match media::output(&self.transform)? {
                Output::Sample(sample) => {
                    let data = media::bytes(&sample, <[u8]>::to_vec)?;
                    return Ok(self.complete(data));
                }
                Output::Nothing => bail!("The encoder kept the picture back"),
                Output::Changed => {
                    unsafe {
                        let kind = self.transform.GetOutputAvailableType(0, 0)?;
                        self.transform.SetOutputType(0, &kind, 0)?;
                    }
                    self.settings.bitrate();
                    self.read_head();
                }
            }
        }
    }

    fn complete(&self, data: Vec<u8>) -> (Vec<u8>, bool) {
        let kinds = kinds(&data);
        let key = kinds.contains(&5);
        if key && !kinds.contains(&7) {
            return ([&self.head[..], &data].concat(), true);
        }
        (data, key)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        unsafe {
            let _ = self.kind.ShutdownObject();
        }
    }
}
