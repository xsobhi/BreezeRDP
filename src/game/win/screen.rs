//! The main screen of this computer, as Windows puts it together on the
//! graphics card (Desktop Duplication). Without the pointer: the viewer has its own.
use super::{
    gpu::{self, Gpu, region},
    nv12::{View, view},
};
use crate::game::{
    camera::Again,
    size::Size,
    trace::{Step, count, say},
};
use anyhow::{Context as _, Result, bail, ensure};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::E_ACCESSDENIED,
        Graphics::{
            Direct3D11::{D3D11_BIND_SHADER_RESOURCE, ID3D11Texture2D},
            Dxgi::{Common::*, *},
        },
        System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency},
    },
    core::Interface as _,
};

/// Where pictures come from.
pub trait Source {
    /// Waits for a new picture, `wait` at most. Returns when it came on the screen.
    fn next(&mut self, gpu: &Gpu, wait: Duration) -> Result<Option<Instant>>;
    /// The newest picture, there after the first `next` that returned a time.
    fn view(&self) -> Option<&View>;
}

/// All screens of a graphics card.
pub fn outputs(adapter: &IDXGIAdapter1) -> Vec<(IDXGIOutput1, DXGI_OUTPUT_DESC)> {
    (0..)
        .map_while(|i| unsafe { adapter.EnumOutputs(i).ok() })
        .filter_map(|o| Some((o.cast().ok()?, unsafe { o.GetDesc().ok()? })))
        .filter(|(_, about)| about.AttachedToDesktop.as_bool())
        .collect()
}

/// Changing the mode takes less. After that it is something else: the lock
/// screen, a permission prompt, a session that nobody looks at.
const GONE: Duration = Duration::from_millis(600);

pub struct Screen {
    output: IDXGIOutput1,
    duplication: Option<IDXGIOutputDuplication>,
    /// Since when there is none.
    lost: Option<Instant>,
    held: bool,
    /// At the start.
    pub size: Size,
    /// Our copy: Windows takes its picture back before it gives the next one.
    copy: Option<(ID3D11Texture2D, View)>,
}

impl Screen {
    /// The main screen and the card it is connected to.
    pub fn main() -> Result<(Gpu, Self)> {
        for adapter in Gpu::all()? {
            for (output, about) in outputs(&adapter) {
                let place = about.DesktopCoordinates;
                if (place.left, place.top) == (0, 0) {
                    let gpu = Gpu::on(&adapter)?;
                    let screen = Self::new(&gpu, output)?;
                    return Ok((gpu, screen));
                }
            }
        }
        bail!("No screen in this session")
    }

    fn new(gpu: &Gpu, output: IDXGIOutput1) -> Result<Self> {
        let duplication = match unsafe { output.DuplicateOutput(&gpu.device) } {
            Err(e) if e.code() == E_ACCESSDENIED => bail!(Again),
            other => other.context("Windows does not let this screen be captured")?,
        };
        let about = unsafe { duplication.GetDesc() };
        // shortcut: a screen that stands on its side is refused, add the turn to
        // the shaders when someone plays on one.
        ensure!(
            matches!(
                about.Rotation,
                DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED
            ),
            "Game mode does not work on a turned screen yet"
        );
        Ok(Self {
            output,
            lost: None,
            held: false,
            size: size(&duplication),
            duplication: Some(duplication),
            copy: None,
        })
    }

    fn take(&mut self, gpu: &Gpu, from: &IDXGIResource) -> Result<()> {
        let from: ID3D11Texture2D = from.cast()?;
        let size = gpu::size(&from);
        // A game may switch the screen to another size.
        if (self.copy.as_ref()).is_none_or(|(texture, _)| gpu::size(texture) != size) {
            let format = DXGI_FORMAT_B8G8R8A8_UNORM;
            let texture = gpu.texture(size, format, D3D11_BIND_SHADER_RESOURCE)?;
            let view = view(gpu, &texture, format).context("Cannot read the screen")?;
            self.copy = Some((texture, view));
        }
        if let Some((to, _)) = &self.copy {
            let part = region(size);
            unsafe {
                (gpu.context).CopySubresourceRegion(to, 0, 0, 0, 0, &from, 0, Some(&part));
            }
        }
        Ok(())
    }
}

impl Source for Screen {
    fn view(&self) -> Option<&View> {
        self.copy.as_ref().map(|(_, view)| view)
    }

    fn next(&mut self, gpu: &Gpu, wait: Duration) -> Result<Option<Instant>> {
        let Some(duplication) = &self.duplication else {
            // Another mode, a permission prompt or the lock screen: it comes back.
            let since = *self.lost.get_or_insert_with(Instant::now);
            self.duplication = unsafe { self.output.DuplicateOutput(&gpu.device) }.ok();
            self.held = false;
            let Some(new) = &self.duplication else {
                ensure!(since.elapsed() < GONE, Again);
                std::thread::sleep(wait.max(Duration::from_millis(5)));
                return Ok(None);
            };
            self.lost = None;
            // For a screen of another size everything is made anew.
            ensure!(size(new) == self.size, Again);
            return Ok(None);
        };
        let mut about = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut picture = None;
        let result = unsafe {
            if std::mem::take(&mut self.held) {
                let _ = duplication.ReleaseFrame();
            }
            duplication.AcquireNextFrame(wait.as_millis() as u32, &mut about, &mut picture)
        };
        match result {
            Ok(()) => self.held = true,
            Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Ok(None),
            // The second one when a viewer minimises its window: no screen any more.
            Err(e) if [DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_INVALID_CALL].contains(&e.code()) => {
                count(Step::Lost);
                say(&e);
                self.duplication = None;
                return Ok(None);
            }
            Err(e) => return Err(e).context("Screen capture stopped"),
        }
        // Zero: only the pointer has moved.
        if about.LastPresentTime == 0 {
            return Ok(None);
        }
        self.take(gpu, &picture.context("No picture")?)?;
        Ok(Some(since(about.LastPresentTime)))
    }
}

fn size(duplication: &IDXGIOutputDuplication) -> Size {
    let mode = unsafe { duplication.GetDesc() }.ModeDesc;
    let rate = mode.RefreshRate;
    let fps = rate.Numerator.div_ceil(rate.Denominator.max(1));
    Size {
        width: mode.Width & !1,
        height: mode.Height & !1,
        // Virtual screens may say 0.
        fps: if fps < 24 { 60 } else { fps.min(240) },
    }
}

/// Windows' own clock to ours.
fn since(then: i64) -> Instant {
    let (mut now, mut second) = (0, 1);
    unsafe {
        let _ = QueryPerformanceCounter(&mut now);
        let _ = QueryPerformanceFrequency(&mut second);
    }
    let passed = (now - then).max(0) as f64 / second.max(1) as f64;
    Instant::now() - Duration::from_secs_f64(passed.min(1.))
}
