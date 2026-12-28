//! The graphics pipeline (MS-RDPEGFX): one thread per connection reads what
//! changed, lets `tiles` pick the cheapest way to show it and `pacing` say how
//! much the line can take. While the line is busy nothing is read, so what is
//! sent next is always the newest state.
use crate::{
    Profile,
    capture::{Display, Snapshot},
    delta::Rect,
    pacing::Pacer,
    tiles::{Canvas, Next, Op, Quality, TILE},
    zgfx::Compressor,
};
use anyhow::{Context, Result, bail, ensure};
use ironrdp_core::{Encode, EncodeResult, WriteCursor, encode_vec};
use ironrdp_egfx::{
    pdu::{
        CacheImportOfferPdu, CapabilitiesAdvertisePdu, CapabilitySet, Color, EndFramePdu, GfxPdu,
        Point, StartFramePdu, Timestamp,
    },
    server::{GraphicsPipelineHandler, GraphicsPipelineServer},
};
use ironrdp_graphics::{
    clearcodec::ClearCodecEncoder,
    progressive::{COEFFICIENTS_PER_COMPONENT, encode_first_pass, rgba_to_ycbcr},
    rdp6::{BgrAChannels, BitmapStreamEncoder},
};
use ironrdp_pdu::{
    codecs::rfx::{
        RfxRectangle,
        progressive::{
            ComponentCodecQuant, FLAG_DWT_REDUCE_EXTRAPOLATE, ProgressiveBlock,
            ProgressiveContextPdu, ProgressiveFrameBeginPdu, ProgressiveFrameEndPdu,
            ProgressiveRegion, ProgressiveSyncPdu, ProgressiveTile, TileSimple,
            encode_progressive_stream,
        },
    },
    geometry::ExclusiveRectangle,
};
use ironrdp_server::{
    DesktopSize, DisplayContext, DisplayUpdate, EgfxServerMessage, GfxContext, GfxServerFactory,
    GfxServerHandle, ServerEvent, ServerEventSender,
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::{mpsc::UnboundedSender, watch};

/// Shortest time between two looks at the desktop.
const FRAME: Duration = Duration::from_millis(16);
/// A delay that no network in a house has.
const FAR: Duration = Duration::from_millis(40);
/// Pictures that take longer than this to be confirmed are worth a line in the
/// log.
const STUCK: Duration = Duration::from_secs(5);
/// A client offers the tiles it kept right after the pipeline opens.
const OFFER: Duration = Duration::from_secs(3);

/// Wakes the one thread that draws. Reasons are read from their own state, so
/// a wake that comes twice costs one extra look.
#[derive(Default)]
pub struct Wake(Mutex<bool>, Condvar);

impl Wake {
    pub fn set(&self) {
        *self.0.lock().unwrap() = true;
        self.1.notify_one();
    }

    pub fn wait(&self, limit: Option<Duration>) {
        let mut set = self.0.lock().unwrap();
        while !*set {
            match limit {
                Some(limit) => {
                    set = self.1.wait_timeout(set, limit).unwrap().0;
                    break;
                }
                None => set = self.1.wait(set).unwrap(),
            }
        }
        *set = false;
    }
}

const CLOSED: &str = "The client closed the graphics pipeline";
/// Bitmap cache slots every client has.
const SLOTS: usize = 1000;

/// What the connection tells the thread that draws.
#[derive(Default)]
struct News {
    /// Counts how often the client opened the pipeline.
    opened: u32,
    closed: bool,
    confirmed: Vec<(u32, bool, Instant)>,
    /// Tiles the client kept from an earlier connection, and their slots.
    offer: Option<Vec<(u64, u16)>>,
}

#[derive(Default)]
struct Link {
    wake: Arc<Wake>,
    news: Mutex<News>,
    /// What the client offered and what was chosen, for the log.
    offered: Mutex<String>,
    /// A viewer of BreezeRDP that shows HEVC.
    hevc: AtomicBool,
    /// Or AV1, which no host makes yet.
    av1: AtomicBool,
}

struct Handler(Arc<Link>);

impl Handler {
    fn tell(&self, change: impl FnOnce(&mut News)) {
        change(&mut self.0.news.lock().unwrap());
        self.0.wake.set();
    }
}

/// 0xa0701 is 10.7.
fn version(number: u32) -> String {
    format!("{}.{}", number >> 16, number >> 8 & 0xff)
}

impl GraphicsPipelineHandler for Handler {
    fn capabilities_advertise(&mut self, offer: &CapabilitiesAdvertisePdu) {
        let versions: Vec<String> = offer.0.iter().map(|c| version(c.version.0)).collect();
        let hevc = offer.1.iter().any(|c| c.version.0 == crate::paint::HEVC);
        self.0.hevc.store(hevc, Ordering::Release);
        let av1 = offer.1.iter().any(|c| c.version.0 == crate::paint::AV1);
        self.0.av1.store(av1, Ordering::Release);
        let more = if hevc { " and HEVC" } else { "" };
        let most = if av1 { " and AV1" } else { "" };
        *self.0.offered.lock().unwrap() = format!("offered {}{more}{most}", versions.join(" "));
    }
    fn on_ready(&mut self, chosen: &CapabilitySet) {
        *self.0.offered.lock().unwrap() += &format!(", using {}", version(chosen.version().0));
        self.tell(|news| news.opened += 1);
    }
    fn on_close(&mut self) {
        self.tell(|news| news.closed = true);
    }
    fn on_frame_ack(&mut self, frame: u32, queue: u32, _: u32) {
        let at = Instant::now();
        self.tell(|news| news.confirmed.push((frame, queue == u32::MAX, at)));
    }
    /// `pacing` decides, by bytes.
    fn max_frames_in_flight(&self) -> u32 {
        0
    }
    fn on_cache_import_offer(&mut self, offer: &CacheImportOfferPdu) -> Vec<u16> {
        let mut slots = Vec::new();
        self.tell(|news| {
            // From the last slot down: the first ones may be in use already.
            let count = offer.cache_entries.len().min(SLOTS / 4 * 3);
            slots = (0..count).map(|i| (SLOTS - i) as u16).collect();
            let keys = offer.cache_entries.iter().map(|e| e.cache_key);
            news.offer = Some(keys.zip(slots.iter().copied()).collect());
        });
        slots
    }
}

/// Makes a pipeline for each connection and hands it to the display.
#[derive(Clone, Default)]
pub struct Graphics {
    sender: Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>,
    link: Arc<Mutex<Arc<Link>>>,
    pub wake: Arc<Wake>,
}

impl Graphics {
    pub fn send(&self, event: ServerEvent) {
        if let Some(sender) = &*self.sender.lock().unwrap() {
            let _ = sender.send(event);
        }
    }
}

impl ServerEventSender for Graphics {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *self.sender.lock().unwrap() = Some(sender);
    }
}

impl GfxServerFactory for Graphics {
    fn build_gfx_handler(&self, _: GfxContext) -> Box<dyn GraphicsPipelineHandler> {
        let link = Arc::new(Link {
            wake: self.wake.clone(),
            ..Link::default()
        });
        *self.link.lock().unwrap() = link.clone();
        Box::new(Handler(link))
    }
}

/// The running thread. Dropping this ends it and waits, so that nothing it
/// drew can reach the next connection.
pub struct Painter {
    link: Arc<Link>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Painter {
    pub fn start(
        display: Display,
        handle: GfxServerHandle,
        ctx: DisplayContext,
        out: UnboundedSender<DisplayUpdate>,
    ) -> Result<Self> {
        let link = display.graphics.link.lock().unwrap().clone();
        let sender = display.graphics.sender.lock().unwrap().clone();
        let stop = Arc::<AtomicBool>::default();
        let mut work = Work {
            sender: sender.context("The server has no event channel")?,
            started: Instant::now(),
            pacer: Pacer::new(Instant::now()),
            text: ClearCodecEncoder::new(),
            compressor: None,
            settled: None,
            surface: 0,
            hidden: None,
            ratio: 0.5,
            drawing: None,
            shown: Vec::new(),
            ahead: HashMap::new(),
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            film: None,
            trust: (0., Instant::now()),
            totals: Totals::default(),
            display,
            handle,
            ctx,
            out,
            link: link.clone(),
            stop: stop.clone(),
        };
        let thread = std::thread::Builder::new()
            .name("graphics".into())
            .spawn(move || {
                #[cfg(target_os = "macos")]
                crate::mac::hurry();
                if let Err(e) = work.run() {
                    eprintln!("Desktop sharing stopped: {e:#}");
                }
                work.report();
            })?;
        Ok(Self {
            link,
            stop,
            thread: Some(thread),
        })
    }

    pub fn opened(&self) -> bool {
        self.link.news.lock().unwrap().opened > 0
    }
}

impl Drop for Painter {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.link.wake.set();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Where the pixels come from.
enum Feed {
    #[cfg(target_os = "linux")]
    View(crate::seat::View, crate::pointers::Pointers),
    Frames(watch::Receiver<Snapshot>),
}

impl Feed {
    /// Bring the canvas up to date. False if the screen has another size now.
    fn read(
        &mut self,
        canvas: &mut Canvas,
        at: Instant,
        #[cfg_attr(not(test), allow(unused_variables))] display: &Display,
    ) -> Result<bool> {
        let whole = Rect {
            x: 0,
            y: 0,
            w: canvas.width,
            h: canvas.height,
        };
        match self {
            #[cfg(target_os = "linux")]
            Self::View(view, _) => {
                let Some(changes) = view.changes()? else {
                    return Ok(false);
                };
                let (w, h) = view.size();
                let real = Rect { w, h, ..whole };
                if real == whole {
                    for r in changes {
                        if let Some(pixels) = view.read(r)? {
                            canvas.update(r, pixels, at);
                        }
                    }
                } else if !changes.is_empty()
                    && let Some(pixels) = view.read(real)?
                {
                    // A shared desktop shown smaller than it is.
                    let mut small = Vec::with_capacity(whole.w * whole.h);
                    for y in 0..whole.h {
                        let row = &pixels[y * real.h / whole.h * real.w..][..real.w];
                        small.extend((0..whole.w).map(|x| row[x * real.w / whole.w]));
                    }
                    canvas.update(whole, &small, at);
                }
            }
            Self::Frames(frames) => {
                if frames.has_changed().context("The desktop capture ended")? {
                    let frame = frames.borrow_and_update().clone();
                    #[cfg(test)]
                    let frame = display.fit(frame);
                    if frame.len() == whole.w * whole.h * 4 {
                        let pixel = |p: &[u8; 4]| u32::from_be_bytes([255, p[0], p[1], p[2]]);
                        let pixels: Vec<u32> = frame.as_chunks::<4>().0.iter().map(pixel).collect();
                        canvas.update(whole, &pixels, at);
                    }
                }
            }
        }
        Ok(true)
    }
}

/// An already encoded message.
struct Packed(Vec<u8>);
impl Encode for Packed {
    fn encode(&self, dst: &mut WriteCursor<'_>) -> EncodeResult<()> {
        dst.write_slice(&self.0);
        Ok(())
    }
    fn name(&self) -> &'static str {
        "graphics"
    }
    fn size(&self) -> usize {
        self.0.len()
    }
}
impl ironrdp_dvc::DvcEncode for Packed {}

/// Commands that the client shows at once, as one frame.
#[derive(Default)]
struct Batch {
    /// Command bytes, and whether they are worth compressing.
    parts: Vec<(Vec<u8>, bool)>,
    frame: Option<u32>,
    size: usize,
    photos: Vec<([Vec<u8>; 3], Rect, Quality)>,
    /// Surface of `photos`.
    target: u16,
    /// Has approximate pictures, which take longer to make for their size.
    pictures: bool,
    /// Time spent on it.
    took: Duration,
    /// When the desktop changed to what this shows completely.
    since: Option<Instant>,
}

#[derive(Default)]
struct Totals {
    bytes: usize,
    frames: usize,
    /// Longest time from a large change until the client showed it.
    longest: Duration,
}

impl Batch {
    fn is_empty(&self) -> bool {
        self.parts.is_empty() && self.photos.is_empty()
    }
}

struct Work {
    display: Display,
    handle: GfxServerHandle,
    ctx: DisplayContext,
    sender: UnboundedSender<ServerEvent>,
    out: UnboundedSender<DisplayUpdate>,
    link: Arc<Link>,
    stop: Arc<AtomicBool>,
    started: Instant,
    pacer: Pacer,
    text: ClearCodecEncoder,
    compressor: Option<Compressor>,
    /// When the client will not answer out of turn any more.
    settled: Option<Instant>,
    surface: u16,
    /// Same size, but not shown.
    hidden: Option<u16>,
    /// Bytes per second that exact pictures can be made at.
    drawing: Option<f64>,
    /// Complete pictures of large changes that are not confirmed.
    shown: Vec<(u32, Instant)>,
    /// Pictures made while the line was busy, with their place, quality and
    /// the time of the last change they contain.
    ahead: HashMap<(usize, usize), ([Vec<u8>; 3], Quality, Instant)>,
    /// The video that plays, its place and the surface it is decoded on.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    film: Option<(crate::film::Film, Rect, u16)>,
    /// Bytes per second it may count on, and since when. It needs less than
    /// the line has, so only trying shows that there is more.
    trust: (f64, Instant),
    totals: Totals,
    /// What compression leaves of the commands, for estimates.
    ratio: f64,
}

const SCALE: ComponentCodecQuant = ComponentCodecQuant {
    ll3: 6,
    hl3: 6,
    lh3: 6,
    hh3: 6,
    hl2: 7,
    lh2: 7,
    hh2: 8,
    hl1: 8,
    lh1: 8,
    hh1: 9,
};
/// Brightness and colour of a rough picture; colour matters less to the eye.
const ROUGH: [ComponentCodecQuant; 2] = [
    ComponentCodecQuant {
        ll3: 7,
        hl3: 8,
        lh3: 8,
        hh3: 9,
        hl2: 9,
        lh2: 9,
        hh2: 10,
        hl1: 11,
        lh1: 11,
        hh1: 12,
    },
    ComponentCodecQuant {
        ll3: 7,
        hl3: 9,
        lh3: 9,
        hh3: 10,
        hl2: 11,
        lh2: 11,
        hh2: 12,
        hl1: 13,
        lh1: 13,
        hh1: 13,
    },
];

/// The same for a picture that is shown only until there is time for a better
/// one: a full screen takes 13 to 31 KB, a quarter of a second on a slow line.
const COARSE: [ComponentCodecQuant; 2] = [
    ComponentCodecQuant {
        ll3: 8,
        hl3: 11,
        lh3: 11,
        hh3: 12,
        hl2: 14,
        lh2: 14,
        hh2: 15,
        hl1: 15,
        lh1: 15,
        hh1: 15,
    },
    ComponentCodecQuant {
        ll3: 10,
        hl3: 13,
        lh3: 13,
        hh3: 15,
        hl2: 15,
        lh2: 15,
        hh2: 15,
        hl1: 15,
        lh1: 15,
        hh1: 15,
    },
];

fn scale(quality: Quality) -> &'static [ComponentCodecQuant; 2] {
    match quality {
        Quality::Unknown | Quality::Coarse => &COARSE,
        Quality::Rough => &ROUGH,
        Quality::Fine | Quality::Exact => &[SCALE; 2],
    }
}

fn edges(r: Rect) -> ExclusiveRectangle {
    ExclusiveRectangle {
        left: r.x as u16,
        top: r.y as u16,
        right: (r.x + r.w) as u16,
        bottom: (r.y + r.h) as u16,
    }
}

fn bytes(pixels: &[u32]) -> Vec<u8> {
    pixels.iter().flat_map(|p| p.to_le_bytes()).collect()
}

/// One tile as three compressed planes.
fn picture(canvas: &Canvas, r: Rect, quality: Quality) -> Result<[Vec<u8>; 3]> {
    // Beyond the edge of the screen the last pixel goes on.
    let pixels = canvas.pixels(r);
    let mut rgba = Vec::with_capacity(TILE * TILE * 4);
    for y in 0..TILE {
        let row = &pixels[y.min(r.h - 1) * r.w..][..r.w];
        for x in 0..TILE {
            let [_, red, green, blue] = row[x.min(r.w - 1)].to_be_bytes();
            rgba.extend([red, green, blue, 255]);
        }
    }
    let mut planes = [[0i16; COEFFICIENTS_PER_COMPONENT]; 3];
    let [y, cb, cr] = &mut planes;
    rgba_to_ycbcr(&rgba, y, cb, cr);
    let mut out = [const { Vec::new() }; 3];
    for (i, (plane, out)) in planes.iter_mut().zip(&mut out).enumerate() {
        let quant = &scale(quality)[i.min(1)];
        let mut data = vec![0; 16 * 1024];
        let len = encode_first_pass(
            plane,
            &mut data,
            quant,
            &ComponentCodecQuant::LOSSLESS,
            true,
        )
        .map_err(|e| anyhow::anyhow!("Picture: {e}"))?;
        data.truncate(len);
        *out = data;
    }
    Ok(out)
}

/// Pictures of tiles that all have the same quality.
fn pictures(tiles: &[([Vec<u8>; 3], Rect, Quality)], frame: u32) -> Result<Vec<u8>> {
    let region = ProgressiveRegion {
        tile_size: TILE as u8,
        rects: tiles
            .iter()
            .map(|(_, r, _)| RfxRectangle {
                x: r.x as u16,
                y: r.y as u16,
                width: r.w as u16,
                height: r.h as u16,
            })
            .collect(),
        quant_vals: scale(tiles[0].2).to_vec(),
        quant_prog_vals: Vec::new(),
        flags: FLAG_DWT_REDUCE_EXTRAPOLATE,
        tiles: tiles
            .iter()
            .map(|(planes, r, _)| {
                ProgressiveTile::Simple(TileSimple {
                    quant_idx_y: 0,
                    quant_idx_cb: 1,
                    quant_idx_cr: 1,
                    x_idx: (r.x / TILE) as u16,
                    y_idx: (r.y / TILE) as u16,
                    flags: 0,
                    y_data: &planes[0],
                    cb_data: &planes[1],
                    cr_data: &planes[2],
                    tail_data: &[],
                })
            })
            .collect(),
    };
    encode_progressive_stream(&[
        ProgressiveBlock::Sync(ProgressiveSyncPdu),
        ProgressiveBlock::Context(ProgressiveContextPdu {
            context_id: 0,
            tile_size: TILE as u16,
            flags: 0,
        }),
        ProgressiveBlock::FrameBegin(ProgressiveFrameBeginPdu {
            frame_index: frame,
            region_count: 1,
        }),
        ProgressiveBlock::Region(region),
        ProgressiveBlock::FrameEnd(ProgressiveFrameEndPdu),
    ])
    .map_err(|e| anyhow::anyhow!("Pictures: {e}"))
}

/// Exact pixels without assuming anything about them.
fn planar(canvas: &Canvas, r: Rect) -> Result<Vec<u8>> {
    let source = bytes(&canvas.pixels(r));
    let mut best = Vec::new();
    for rle in [true, false] {
        let mut data = vec![0; source.len() + 1024];
        // Compressing noise can overflow; then the plain form is smaller.
        if let Ok(len) = BitmapStreamEncoder::new(r.w, r.h)
            .encode_bitmap::<BgrAChannels>(&source, &mut data, rle)
        {
            data.truncate(len);
            if best.is_empty() || data.len() < best.len() {
                best = data;
            }
        }
    }
    ensure!(!best.is_empty(), "Planar encoder failed");
    Ok(best)
}

/// The command in an uncompressed message (MS-RDPEGFX 2.2.5).
fn unwrap(message: &[u8]) -> Option<Vec<u8>> {
    const ONE: u8 = 0xe0;
    const SEVERAL: u8 = 0xe1;
    const PLAIN: u8 = 0x04;
    match message {
        [ONE, PLAIN, command @ ..] => Some(command.to_vec()),
        // The number of pieces and the size of all, then each with its size.
        [SEVERAL, _, _, _, _, _, _, rest @ ..] => {
            let (mut out, mut rest) = (Vec::new(), rest);
            while let Some((size, more)) = rest.split_first_chunk::<4>() {
                let (piece, more) = more.split_at_checked(u32::from_le_bytes(*size) as usize)?;
                out.extend(piece.strip_prefix(&[PLAIN])?);
                rest = more;
            }
            Some(out)
        }
        _ => None,
    }
}

/// Queue commands and take them out again under one lock. With each answer to
/// the client the server sends whatever is queued, which would be too early.
fn take(
    handle: &GfxServerHandle,
    make: impl FnOnce(&mut GraphicsPipelineServer) -> Option<u32>,
) -> (Option<u32>, Vec<ironrdp_dvc::DvcMessage>) {
    let mut server = handle.lock().unwrap();
    (make(&mut server), server.drain_output())
}

impl Work {
    fn feed(&self) -> Result<Feed> {
        #[cfg(target_os = "linux")]
        if let Some(view) = self.display.view(&self.link.wake)? {
            let ctx = &self.ctx;
            let pointers =
                crate::pointers::Pointers::new(ctx.pointer_cache_size, ctx.max_pointer_size);
            return Ok(Feed::View(view, pointers));
        }
        // macOS shows 60 pictures a second and leaves out whole ones: 25 would
        // become 20.
        let fps = match self.display.profile {
            _ if self.display.layout.wide() => 60,
            Profile::Balanced if cfg!(target_os = "macos") => 30,
            profile => profile.fps(),
        };
        let pace = 1000 / u64::from(fps);
        let mut frames = self.display.frames(Arc::new(pace.into()))?;
        frames.mark_changed();
        Ok(Feed::Frames(frames))
    }

    fn run(&mut self) -> Result<()> {
        while !self.stop.load(Ordering::Acquire) && self.link.news.lock().unwrap().opened == 0 {
            self.link.wake.wait(None);
        }
        let mut feed = self.feed()?;
        let layout = self.display.layout.clone();
        let mut canvas = Canvas::new(0, 0, 0);
        let (mut opened, mut looked, mut busy) = (0, None::<Instant>, Duration::ZERO);
        let (mut hidden, mut stuck) = (None::<Instant>, false);
        while !self.stop.load(Ordering::Acquire) {
            let news = {
                let mut news = self.link.news.lock().unwrap();
                let opened = news.opened;
                let fresh = News {
                    opened,
                    ..News::default()
                };
                std::mem::replace(&mut *news, fresh)
            };
            // A client does this when it could not follow. Better a new
            // connection than a picture that stands still.
            ensure!(!news.closed, CLOSED);
            for (frame, blind, at) in news.confirmed {
                self.pacer.blind = blind;
                self.pacer.confirmed(frame, at);
                self.shown.retain(|&(shown, since)| {
                    let done = frame.wrapping_sub(shown) < u32::MAX / 2;
                    if done {
                        self.totals.longest = self.totals.longest.max(at - since);
                    }
                    !done
                });
                // Its offer would have come before this.
                if self.settled.is_some() {
                    self.settled = Some(at);
                }
            }
            if opened != news.opened {
                opened = news.opened;
                self.pacer = Pacer::new(Instant::now());
                self.text = ClearCodecEncoder::new();
                self.compressor = None;
                self.settled = Some(Instant::now() + OFFER);
                canvas = self.open(layout.current())?;
                self.reread(&mut feed)?;
            }
            if let Some(kept) = news.offer {
                canvas.remember(kept);
                self.settled = Some(Instant::now());
            }
            let speed = self.pacer.speed();
            let turned = speed.is_some_and(|s| layout.line(s, Instant::now()));
            if let Some(size) = layout.apply() {
                self.resize(&mut canvas, size)?;
                self.reread(&mut feed)?;
            } else if turned {
                self.reread(&mut feed)?;
            }
            let now = Instant::now();
            // Some clients flip this while they connect.
            if self.ctx.display_suppressed.load(Ordering::Relaxed) {
                if now - *hidden.get_or_insert(now) >= Duration::from_secs(1) {
                    self.link.wake.wait(Some(Duration::from_millis(200)));
                    continue;
                }
            } else {
                hidden = None;
            }
            if self.display.refresh.swap(false, Ordering::AcqRel) {
                canvas.forget();
            }
            #[cfg(target_os = "linux")]
            if let Feed::View(view, pointers) = &mut feed
                && let Some(pointer) = view.pointer(pointers)
            {
                let _ = self.out.send(pointer);
            }
            // Leave time to the desktop itself, but never so much that it shows.
            let pause = FRAME.max(busy.min(Duration::from_millis(60)));
            let next = looked.map_or(now, |at| at + pause);
            if now < next && !canvas.waiting() {
                std::thread::sleep(next - now);
                continue;
            }
            let room = self.pacer.room(true, now);
            if room == 0 {
                self.trust.0 = 0.;
                if let Some((rect, quality)) = canvas.soon(|r, quality| {
                    let made = self.ahead.get(&(r.x, r.y));
                    made.is_some_and(|m| m.1 == quality && m.2 == canvas.changed(r))
                }) {
                    let picture = picture(&canvas, rect, quality)?;
                    let made = (picture, quality, canvas.changed(rect));
                    self.ahead.insert((rect.x, rect.y), made);
                    continue;
                }
                let pause = self.pacer.pause(true);
                self.link.wake.wait(Some(pause.unwrap_or(STUCK)));
                let waited = self.pacer.waited(Instant::now());
                if waited < STUCK {
                    stuck = false;
                } else if !stuck {
                    stuck = true;
                    println!("No picture was confirmed for {} s", waited.as_secs());
                }
                continue;
            }
            let mut batch = Batch::default();
            // What is waiting goes out between two looks.
            if now >= next {
                looked = Some(now);
                if !feed.read(&mut canvas, now, &self.display)? {
                    #[cfg(target_os = "linux")]
                    if let Feed::View(view, _) = &feed {
                        layout.moved(view.size())?;
                    }
                    continue;
                }
                // Making it takes time as well, on a busy machine more than
                // sending it.
                let line = self.pacer.speed();
                let speed = match (line, self.drawing) {
                    (Some(line), Some(drawing)) => Some(1. / (1. / line + 1. / drawing)),
                    _ => line,
                };
                canvas.run_bytes = 4. * self.ratio;
                canvas.far = self.pacer.delay() >= FAR;
                canvas.focus = layout.pointed().map(|(x, y)| (x.into(), y.into()));
                for command in canvas.settle(now, speed) {
                    self.encode(&mut batch, &mut canvas, command)?;
                }
                busy = now.elapsed();
            }
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if canvas.film().is_none()
                && let Some((_, _, old)) = self.film.take()
            {
                self.queue(&mut batch, true, |s| {
                    s.delete_surface(old);
                    None
                })?;
            }
            let speed = self.pacer.speed();
            while batch.size < room
                && let Next::Op(op) = canvas.next(now, speed, false)
            {
                self.encode(&mut batch, &mut canvas, op)?;
            }
            if let Some(show) = canvas.finish() {
                self.encode(&mut batch, &mut canvas, show)?;
            }
            // Improvements wait until the line is nearly empty.
            let mut rest = Next::Nothing;
            if batch.is_empty() {
                let room = self.pacer.room(false, now);
                let speed = self.pacer.hoped();
                while batch.size < room {
                    match canvas.next(now, speed, true) {
                        Next::Op(op) => self.encode(&mut batch, &mut canvas, op)?,
                        other => {
                            rest = other;
                            self.pacer.idle();
                            break;
                        }
                    }
                }
            }
            let sent = self.flush(&mut batch)?;
            if !sent {
                let polled = matches!(feed, Feed::Frames(_)) || self.pacer.blind;
                let pace = self.pacer.pause(false);
                let later = match rest {
                    Next::Later(time) => Some(time),
                    _ => None,
                };
                let poll = polled.then_some(Duration::from_millis(20));
                self.link
                    .wake
                    .wait([poll, later, pace].into_iter().flatten().min());
            }
        }
        Ok(())
    }

    /// Everything has to be looked at again, in the size the client has now.
    fn reread(&self, feed: &mut Feed) -> Result<()> {
        match feed {
            #[cfg(target_os = "linux")]
            Feed::View(view, _) => view.reread(),
            Feed::Frames(_) => *feed = self.feed()?,
        }
        Ok(())
    }

    /// A pipeline the client just opened has no surface and an empty cache.
    fn open(&mut self, size: DesktopSize) -> Result<Canvas> {
        let server = self.handle.lock().unwrap();
        let able = server.codec_capabilities();
        // Cache size over the size of a tile. FreeRDP has 4096 slots at most.
        let slots = if able.small_cache { SLOTS } else { 4000 };
        let rough = able.remotefx_progressive;
        *self.link.offered.lock().unwrap() += &format!(
            " (progressive {rough}, H.264 {}, small cache {})",
            able.avc420, able.small_cache
        );
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let films = able.avc420 && crate::film::available();
        drop(server);
        let mut canvas = Canvas::new(size.width.into(), size.height.into(), slots);
        canvas.rough = rough;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            canvas.films = films;
        }
        self.resize(&mut canvas, size)?;
        Ok(canvas)
    }

    fn resize(&mut self, canvas: &mut Canvas, size: DesktopSize) -> Result<()> {
        canvas.resized(size.width.into(), size.height.into());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            self.film = None;
        }
        let mut batch = Batch::default();
        let (mut surface, mut hidden) = (None, None);
        self.queue(&mut batch, true, |server| {
            server.resize(size.width, size.height);
            surface = server.create_surface(size.width, size.height);
            server.map_surface_to_output(surface?, 0, 0);
            if canvas.rough {
                hidden = server.create_surface(size.width, size.height);
            }
            None
        })?;
        self.surface = surface.context(CLOSED)?;
        self.hidden = hidden;
        canvas.stages = hidden.is_some();
        self.flush(&mut batch)?;
        let _ = self.out.send(DisplayUpdate::GraphicsResize(size));
        Ok(())
    }

    /// Add the commands that `make` queues. All of a batch becomes one frame.
    fn queue(
        &mut self,
        batch: &mut Batch,
        pack: bool,
        make: impl FnOnce(&mut GraphicsPipelineServer) -> Option<u32>,
    ) -> Result<bool> {
        const START: u16 = 0x0b;
        const END: u16 = 0x0c;
        let (frame, messages) = take(&self.handle, make);
        for message in messages {
            let wrapped = encode_vec(message.as_ref()).map_err(|e| anyhow::anyhow!("{e}"))?;
            let command = unwrap(&wrapped).context("Graphics command too large")?;
            let command = &command[..];
            if [START, END].contains(&u16::from_le_bytes([command[0], command[1]])) {
                continue;
            }
            let ratio = if pack { self.ratio } else { 1. };
            batch.size += (command.len() as f64 * ratio) as usize + 1;
            match batch.parts.last_mut() {
                Some((bytes, same)) if *same == pack => bytes.extend(command),
                _ => batch.parts.push((command.to_vec(), pack)),
            }
        }
        batch.frame = frame.or(batch.frame);
        Ok(frame.is_some())
    }

    fn encode(&mut self, batch: &mut Batch, canvas: &mut Canvas, op: Op) -> Result<()> {
        let start = Instant::now();
        let done = self.command(batch, canvas, op);
        batch.took += start.elapsed();
        done
    }

    fn command(&mut self, batch: &mut Batch, canvas: &mut Canvas, op: Op) -> Result<()> {
        let hidden = self.hidden.unwrap_or(self.surface);
        let target = |x: usize, y: usize| {
            if canvas.hidden(x, y) {
                hidden
            } else {
                self.surface
            }
        };
        if let Op::Photo { rect, quality } = op {
            let id = target(rect.x, rect.y);
            if batch
                .photos
                .first()
                .is_some_and(|p| p.2 != quality || batch.target != id)
            {
                self.photos(batch)?;
            }
            batch.target = id;
            batch.pictures = true;
            let ready = self
                .ahead
                .remove(&(rect.x, rect.y))
                .filter(|(_, made, at)| *made == quality && *at == canvas.changed(rect));
            let picture = match ready {
                Some((picture, ..)) => picture,
                None => picture(canvas, rect, quality)?,
            };
            batch.size += picture.iter().map(Vec::len).sum::<usize>() + 5;
            batch.photos.push((picture, rect, quality));
            return Ok(());
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if let Op::Film { area, rects } = op {
            self.photos(batch)?;
            if let Err(e) = self.play(batch, canvas, area, rects) {
                // The tiles count as rough and get better the usual way.
                eprintln!("No video any more: {e:#}");
                canvas.no_films();
            }
            return Ok(());
        }
        let time = self.started.elapsed().as_millis() as u32;
        let point = |x: usize, y: usize| Point {
            x: x as u16,
            y: y as u16,
        };
        let id = match &op {
            Op::Text(r) | Op::Exact(r) => target(r.x, r.y),
            Op::Fill { rects, .. } => target(rects[0].x, rects[0].y),
            Op::Copy { x, y, .. } | Op::Paste { x, y, .. } => target(*x, *y),
            _ => self.surface,
        };
        // In the order decided: a rough tile must not land on its exact pixels.
        self.photos(batch)?;
        let mut between = |from: u16, to: u16, rects: Vec<Rect>| -> Result<bool> {
            for r in rects {
                let at = vec![point(r.x, r.y)];
                let sent = self.queue(batch, true, |s| {
                    s.try_send_surface_to_surface(from, edges(r), to, at, time)
                        .ok()
                })?;
                ensure!(sent, CLOSED);
            }
            Ok(true)
        };
        let sent = match op {
            Op::Stage(rects) => between(id, hidden, rects)?,
            Op::Show { gaps, rects, since } => {
                between(id, hidden, gaps)?;
                between(hidden, id, rects)?;
                batch.since = since;
                self.ahead.clear();
                true
            }
            Op::Photo { .. } | Op::Film { .. } => unreachable!(),
            Op::Text(r) => {
                let source = bytes(&canvas.pixels(r));
                let data = self.text.encode(&source, r.w as u16, r.h as u16);
                self.queue(batch, true, |s| {
                    s.send_clearcodec_frame(id, edges(r), data, time)
                })?
            }
            Op::Exact(r) => {
                let data = planar(canvas, r)?;
                let slow = self.slow();
                let size = data.len() as f64 * if slow { self.ratio } else { 1. };
                let pixels = (r.w * r.h) as f64;
                // Small ones say little.
                let share = (pixels / 40_000.).min(0.1);
                canvas.photo_bytes += (size / pixels - canvas.photo_bytes) * share;
                self.queue(batch, slow, |s| {
                    s.try_send_planar_region(id, data, edges(r), time).ok()
                })?
            }
            Op::Fill { color, rects } => {
                let [xa, r, g, b] = color.to_be_bytes();
                let rects = rects.into_iter().map(edges).collect();
                self.queue(batch, true, |s| {
                    s.try_send_solid_fill(id, Color { b, g, r, xa }, rects, time)
                        .ok()
                })?
            }
            Op::Copy { from, x, y } => self.queue(batch, true, |s| {
                s.try_send_surface_to_surface(id, edges(from), id, vec![point(x, y)], time)
                    .ok()
            })?,
            Op::Paste { slot, x, y } => self.queue(batch, true, |s| {
                s.try_send_cache_to_surface(slot, id, vec![point(x, y)], time)
                    .ok()
            })?,
            Op::Keep { slot, key, rect } => self.queue(batch, true, |s| {
                s.try_send_surface_to_cache(id, edges(rect), slot, key, time)
                    .ok()
            })?,
        };
        // Codec state and cache differ from the client's now. Starting again
        // is safe, going on is not.
        ensure!(sent, CLOSED);
        Ok(())
    }

    /// The next picture of a video. It is decoded on a surface of its own and
    /// only what changed in it is copied to the desktop.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn play(
        &mut self,
        batch: &mut Batch,
        canvas: &mut Canvas,
        area: Rect,
        rects: Vec<Rect>,
    ) -> Result<()> {
        use crate::film::{Film, size};
        use ironrdp_egfx::pdu::Avc420Region;
        let main = self.surface;
        let time = self.started.elapsed().as_millis() as u32;
        let speed = self.pacer.speed().unwrap_or(125_000.);
        let more = 1. + self.trust.1.elapsed().as_secs_f64().min(1.) * 0.1;
        let speed = if speed < crate::tiles::THIN {
            speed * 0.8
        } else {
            speed.max(self.trust.0 * more)
        };
        self.trust = (speed, Instant::now());
        if self.film.as_ref().is_none_or(|f| f.1 != area) {
            let old = self.film.take();
            let (width, height) = size(area.w, area.h);
            let mut id = None;
            self.queue(batch, true, |s| {
                if let Some((_, _, old)) = old {
                    s.delete_surface(old);
                }
                id = s.create_surface(width as u16, height as u16);
                // It would be black until the first picture is decoded, and
                // some decoders are late with that one or leave it out.
                let start = vec![Point { x: 0, y: 0 }];
                s.try_send_surface_to_surface(main, edges(area), id?, start, time)
                    .ok()
            })?;
            #[cfg(target_os = "macos")]
            let film = if self.link.hevc.load(Ordering::Acquire) {
                // A chip without HEVC has H.264.
                Film::of(crate::film::Kind::Hevc, area.w, area.h, speed)
                    .or_else(|_| Film::new(area.w, area.h, speed))?
            } else {
                Film::new(area.w, area.h, speed)?
            };
            #[cfg(not(target_os = "macos"))]
            let film = Film::new(area.w, area.h, speed)?;
            self.film = Some((film, area, id.context(CLOSED)?));
        }
        let (film, _, id) = self.film.as_mut().context("no video")?;
        let id = *id;
        let pixels = canvas.pixels(area);
        let data = film.encode(pixels.chunks(area.w), speed, time.into())?;
        if data.is_empty() {
            return Ok(());
        }
        let inside = |r: &Rect| Rect {
            x: r.x - area.x,
            y: r.y - area.y,
            ..*r
        };
        let regions: Vec<Avc420Region> = rects
            .iter()
            .map(|r| {
                let e = edges(inside(r));
                Avc420Region::new(e.left, e.top, e.right, e.bottom, 26, 100)
            })
            .collect();
        // Nothing in it is worth compressing.
        let mut sent = self.queue(batch, false, |s| {
            s.try_send_avc420_frame(id, &data, &regions, time).ok()
        })?;
        for r in rects {
            let at = vec![Point {
                x: r.x as u16,
                y: r.y as u16,
            }];
            sent &= self.queue(batch, true, |s| {
                s.try_send_surface_to_surface(id, edges(inside(&r)), main, at, time)
                    .ok()
            })?;
        }
        ensure!(sent, CLOSED);
        batch.pictures = true;
        Ok(())
    }

    /// Compression of pictures saves a third and takes longer than a very fast
    /// line needs for that.
    fn slow(&self) -> bool {
        self.pacer.speed().is_none_or(|s| s < 5_000_000.)
    }

    fn photos(&mut self, batch: &mut Batch) -> Result<()> {
        if batch.photos.is_empty() {
            return Ok(());
        }
        let time = self.started.elapsed().as_millis() as u32;
        // One command stays below the 64 KB of a compressed piece.
        let mut tiles = std::mem::take(&mut batch.photos);
        while !tiles.is_empty() {
            let mut size = 0;
            let count = tiles
                .iter()
                .take_while(|(planes, ..)| {
                    size += planes.iter().map(Vec::len).sum::<usize>() + 32;
                    size < 60_000
                })
                .count()
                .max(1);
            let data = pictures(&tiles[..count], time)?;
            tiles.drain(..count);
            let size = batch.size;
            let id = batch.target;
            // The headers of the tiles are a third of a rough picture.
            let slow = self.slow();
            let sent = self.queue(batch, slow, |s| {
                s.send_remotefx_progressive_frame(id, 0, data, time)
            })?;
            ensure!(sent, CLOSED);
            // Counted when the tile was encoded.
            batch.size = size;
        }
        Ok(())
    }

    /// How this connection went, without anything that was shown.
    fn report(&self) {
        if self.totals.frames == 0 {
            return;
        }
        println!(
            "Graphics: {:.0} kbit/s, delay {} ms, {} kB in {} frames, a large change took {} ms at most; {}",
            self.pacer.speed().unwrap_or(0.) / 125.,
            self.pacer.delay().as_millis(),
            self.totals.bytes / 1000,
            self.totals.frames,
            self.totals.longest.as_millis(),
            self.link.offered.lock().unwrap(),
        );
    }

    fn flush(&mut self, batch: &mut Batch) -> Result<bool> {
        let start = Instant::now();
        self.photos(batch)?;
        if batch.parts.is_empty() {
            return Ok(false);
        }
        if let Some(frame_id) = batch.frame {
            let ms = self.started.elapsed().as_millis() as u64;
            let start = GfxPdu::StartFrame(StartFramePdu {
                timestamp: Timestamp {
                    milliseconds: (ms % 1000) as u16,
                    seconds: (ms / 1000 % 60) as u8,
                    minutes: (ms / 60_000 % 60) as u8,
                    hours: (ms / 3_600_000 % 24) as u16,
                },
                frame_id,
            });
            let end = GfxPdu::EndFrame(EndFramePdu { frame_id });
            let encode = |pdu| encode_vec(&pdu).map_err(|e| anyhow::anyhow!("{e}"));
            batch.parts[0].0.splice(0..0, encode(start)?);
            batch.parts.last_mut().unwrap().0.extend(encode(end)?);
        }
        // Answers of the pipeline itself enter the client's history at a time
        // we do not know. Until they are over nothing refers to the past.
        if self.settled.is_some_and(|at| at <= Instant::now()) {
            self.settled = None;
            self.compressor = None;
        }
        if self.settled.is_some() {
            self.compressor = None;
        }
        let compressor = self.compressor.get_or_insert_with(Compressor::new);
        let mut total = 0;
        let mut messages: Vec<ironrdp_dvc::DvcMessage> = Vec::new();
        for (bytes, pack) in std::mem::take(&mut batch.parts) {
            let packed = compressor.wrap(&bytes, pack);
            if pack && bytes.len() > 500 {
                let ratio = packed.len() as f64 / bytes.len() as f64;
                self.ratio = self.ratio * 0.8 + ratio * 0.2;
            }
            // Headers for each piece of 1590 bytes.
            total += packed.len() + packed.len().div_ceil(1590) * 30;
            messages.push(Box::new(Packed(packed)));
        }
        let now = Instant::now();
        let took = batch.took + (now - start);
        if !std::mem::take(&mut batch.pictures) && total > 2000 {
            let sample = total as f64 / took.as_secs_f64().max(1e-6);
            self.drawing = Some(self.drawing.map_or(sample, |d| d * 0.8 + sample * 0.2));
        }
        self.totals.bytes += total;
        self.totals.frames += 1;
        if let (Some(frame), Some(since)) = (batch.frame, batch.since.take()) {
            self.shown.push((frame, since));
        }
        let channel = {
            let mut server = self.handle.lock().unwrap();
            // Only the last command of a frame is ever confirmed.
            server.expire_frames(now - Duration::from_secs(60).min(now - self.started));
            server.channel_id()
        };
        let Some(channel) = channel else {
            bail!(CLOSED);
        };
        if let Some(frame) = batch.frame {
            self.pacer.sent(frame, total, now);
        }
        let flags = ironrdp_svc::ChannelFlags::SHOW_PROTOCOL;
        let messages = ironrdp_dvc::encode_dvc_messages(channel, messages, flags)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        // Without a receiver the connection is over and so is this thread.
        let _ = self
            .sender
            .send(ServerEvent::Egfx(EgfxServerMessage::SendMessages {
                messages,
            }));
        Ok(true)
    }
}

#[test]
fn acknowledgements_never_carry_commands_away() {
    use ironrdp_dvc::DvcProcessor;
    use ironrdp_egfx::pdu::{CapabilitiesV8Flags, FrameAcknowledgePdu, QueueDepth};
    let mut server = GraphicsPipelineServer::new(Box::new(Handler(Arc::default())));
    server.start(1).unwrap();
    let flags = CapabilitiesV8Flags::empty();
    let hello = CapabilitiesAdvertisePdu::from_typed(&[CapabilitySet::V8 { flags }]);
    let hello = encode_vec(&GfxPdu::CapabilitiesAdvertise(hello)).unwrap();
    server.process(1, &hello).unwrap();
    server.resize(640, 480);
    let id = server.create_surface(640, 480).unwrap();
    server.drain_output();
    let handle = Arc::new(Mutex::new(server));
    let (client, done) = (handle.clone(), Arc::new(AtomicBool::new(false)));
    let ended = done.clone();
    let answers = std::thread::spawn(move || {
        let ack = encode_vec(&GfxPdu::FrameAcknowledge(FrameAcknowledgePdu {
            queue_depth: QueueDepth::Unavailable,
            frame_id: 0,
            total_frames_decoded: 0,
        }));
        let (ack, mut stolen) = (ack.unwrap(), 0);
        while !ended.load(Ordering::Acquire) {
            stolen += client.lock().unwrap().process(1, &ack).unwrap().len();
        }
        stolen
    });
    let all = edges(Rect {
        x: 0,
        y: 0,
        w: 64,
        h: 64,
    });
    for _ in 0..50_000 {
        let data = vec![0; 8];
        let (frame, messages) = take(&handle, |s| {
            s.send_clearcodec_frame(id, all.clone(), data, 0)
        });
        assert!(frame.is_some());
        assert_eq!(messages.len(), 3);
    }
    done.store(true, Ordering::Release);
    assert_eq!(answers.join().unwrap(), 0);
}
