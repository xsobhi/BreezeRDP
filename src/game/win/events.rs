//! The encoders of graphics cards say when they want a picture or have one ready.
use anyhow::{Context as _, Result, bail};
use std::{
    sync::mpsc::{Receiver, channel},
    time::Duration,
};
use windows::{Win32::Media::MediaFoundation::*, core::Interface as _};

/// An encoder that takes longer than this for a picture has stopped working.
const PATIENCE: Duration = Duration::from_millis(500);

pub struct Events {
    hear: Receiver<MF_EVENT_TYPE>,
    wants: u32,
    has: u32,
}

struct Speaker(IMFMediaEventGenerator);
// Media Foundation's own objects may be used from any thread.
unsafe impl Send for Speaker {}

impl Events {
    pub fn of(transform: &IMFTransform) -> Result<Self> {
        let speaker = Speaker(transform.cast()?);
        let (say, hear) = channel();
        std::thread::spawn(move || {
            let speaker = speaker;
            let wait = MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS(0);
            // Fails once the encoder is shut down.
            while let Ok(event) = unsafe { speaker.0.GetEvent(wait) } {
                let Ok(kind) = (unsafe { event.GetType() }) else {
                    break;
                };
                if say.send(MF_EVENT_TYPE(kind as i32)).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            hear,
            wants: 0,
            has: 0,
        })
    }

    /// Until it wants a picture.
    pub fn wants(&mut self) -> Result<()> {
        while self.wants == 0 {
            self.wait()?;
        }
        self.wants -= 1;
        Ok(())
    }

    /// Until it has a picture ready.
    pub fn has(&mut self) -> Result<()> {
        while self.has == 0 {
            self.wait()?;
        }
        self.has -= 1;
        Ok(())
    }

    #[allow(non_upper_case_globals)]
    fn wait(&mut self) -> Result<()> {
        let event = self.hear.recv_timeout(PATIENCE);
        match event.context("The encoder does not answer")? {
            METransformNeedInput => self.wants += 1,
            METransformHaveOutput => self.has += 1,
            MEError => bail!("The encoder failed"),
            _ => {}
        }
        Ok(())
    }
}
