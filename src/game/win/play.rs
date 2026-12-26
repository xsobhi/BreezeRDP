//! The viewer's loop: decodes every picture, since the next one builds on it, and
//! shows only the newest.
use super::{
    convert::Convert,
    decode::Decoder,
    decoders,
    gpu::Gpu,
    media,
    nv12::{Nv12, Target, target, whole},
    pattern::Reader,
    show::{Label, Show},
};
use crate::game::{
    Codec,
    camera::Again,
    head::Head,
    numbers::Way,
    recv::Whole,
    trace::{Step, count},
};
use anyhow::{Context as _, Result, anyhow};
use std::{sync::Arc, time::Instant};
use tokio::sync::{Notify, mpsc::Receiver};
use windows::Win32::{
    Foundation::HWND,
    Graphics::{Direct3D11::D3D11_BIND_RENDER_TARGET, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM},
};

/// What the player asks and tells the others.
pub trait Stage {
    /// Where in a window of this size the picture goes: left, top, width, height.
    fn place(&self, window: (u32, u32)) -> [u32; 4];
    fn labels(&self) -> Vec<Label>;
    fn passed(&mut self, way: &Way, gpu: &Gpu, picture: &Nv12) -> Result<()>;
}

/// The window, or a texture if there is none.
enum Canvas {
    Window(Show),
    Memory(Target),
}

pub struct Player {
    gpu: Gpu,
    convert: Convert,
    decoder: Decoder,
    canvas: Canvas,
    picture: Option<Nv12>,
}

impl Player {
    /// Without a window everything is done but the last step.
    pub fn new(window: Option<HWND>) -> Result<Self> {
        media::start()?;
        let gpu = Gpu::first()?;
        // Without a desktop Windows has no swap chain for anybody (0x887A0022).
        #[cfg(test)]
        let window =
            window.filter(|_| !crate::native::ALONE.load(std::sync::atomic::Ordering::Relaxed));
        let canvas = match window {
            Some(window) => Canvas::Window(Show::new(&gpu, window)?),
            None => {
                let format = DXGI_FORMAT_B8G8R8A8_UNORM;
                let texture = gpu.texture((1920, 1080), format, D3D11_BIND_RENDER_TARGET)?;
                Canvas::Memory(target(&gpu, &texture, format).context("Cannot draw")?)
            }
        };
        Ok(Self {
            convert: Convert::new(&gpu)?,
            decoder: Decoder::new(&gpu, Codec::H264)?,
            canvas,
            gpu,
            picture: None,
        })
    }

    /// For test pictures of this width.
    pub fn reader(&self, width: u32) -> Result<Reader> {
        Reader::new(&self.gpu, width)
    }

    fn decode(&mut self, bytes: &[u8]) -> Result<Head> {
        let (head, data) = Head::split(bytes).context("Unknown picture")?;
        let size = (u32::from(head.size.0), u32::from(head.size.1));
        if self.picture.as_ref().is_none_or(|p| p.size != size) {
            self.picture = Some(Nv12::new(&self.gpu, size)?);
        }
        let picture = self.picture.as_ref().context("No picture")?;
        if self.decoder.codec != head.codec {
            self.decoder = Decoder::new(&self.gpu, head.codec)?;
        }
        self.decoder.decode(&self.gpu, data, picture)?;
        Ok(head)
    }

    fn show(&mut self, stage: &dyn Stage) -> Result<()> {
        let (gpu, Some(picture)) = (&self.gpu, &self.picture) else {
            return Ok(());
        };
        match &mut self.canvas {
            Canvas::Window(show) => show.picture(
                gpu,
                &self.convert,
                picture,
                |size| stage.place(size),
                &stage.labels(),
            ),
            Canvas::Memory(to) => {
                self.convert.screen(gpu, picture, to, whole(1920, 1080));
                unsafe { gpu.context.Flush() };
                Ok(())
            }
        }
    }

    /// Until nobody sends pictures any more. `help`: asks the host for a key picture.
    pub fn play(
        &mut self,
        mut pictures: Receiver<Option<Whole>>,
        help: &Arc<Notify>,
        stage: &mut dyn Stage,
    ) -> Result<()> {
        let mut failures = 0;
        while let Some(next) = pictures.blocking_recv() {
            let mut way = None;
            let mut next = Some(next);
            while let Some(item) = next {
                if let Some(whole) = item {
                    let taken = Instant::now();
                    match self.decode(&whole.data) {
                        Ok(head) => {
                            failures = 0;
                            count(Step::Decoded);
                            let this = Way {
                                head,
                                key: whole.key,
                                bytes: whole.data.len(),
                                first: whole.came.0,
                                whole: whole.came.1,
                                taken,
                                decoded: Instant::now(),
                                shown: None,
                            };
                            if let Some(before) = way.replace(this)
                                && let Some(picture) = &self.picture
                            {
                                stage.passed(&before, &self.gpu, picture)?;
                            }
                        }
                        Err(e) => {
                            failures += 1;
                            eprintln!("Game mode: picture {}: {e:#}", whole.number);
                            // After a lost connection to the graphics card, for example.
                            let codec = self.decoder.codec;
                            if failures > 5 {
                                let again = decoders::refuse(codec);
                                return Err(if again { anyhow!(Again) } else { e });
                            }
                            self.decoder = Decoder::new(&self.gpu, codec)?;
                            help.notify_one();
                        }
                    }
                }
                next = pictures.try_recv().ok();
            }
            self.show(stage)?;
            count(Step::Shown);
            if let (Some(way), Some(picture)) = (&mut way, &self.picture) {
                way.shown = Some(Instant::now());
                stage.passed(way, &self.gpu, picture)?;
            }
        }
        Ok(())
    }
}
