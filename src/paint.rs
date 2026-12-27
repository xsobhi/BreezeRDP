//! Pictures of the graphics channel are decoded beside the connection. A large one
//! takes a slow computer a tenth of a second, and behind it on the same line wait
//! sound and the answers to what a person does.
use anyhow::{Context, Result};
use ironrdp_dvc::{
    DvcClientProcessor, DvcMessage, DvcMessageBatch, DvcProcessor, encode_dvc_messages,
};
use ironrdp_egfx::{
    client::GraphicsPipelineClient,
    pdu::{CapabilityVersion, GfxPdu, QueueDepth, RawCapabilitySet},
};
use ironrdp_pdu::PduResult;
use ironrdp_session::{CompositedGraphics, composite_graphics_pipeline, image::DecodedImage};
use std::{collections::VecDeque, time::Duration};
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::{JoinHandle, spawn_blocking},
    time::{Instant, sleep_until},
};

/// Above this the line has to wait. The server stops long before, because it gets
/// no acknowledgement for a picture that still waits here.
const MOST: usize = 64 << 20;

/// How our viewer tells our host that it takes HEVC as well: a capability set
/// "BR" 1 behind the counted ones, where Microsoft's clients have such too and
/// other servers do not look. The video then comes where H.264 would.
pub const HEVC: u32 = 0x4252_0001;
/// The same for AV1, "BR" 2. No host makes it yet. One that does puts these four
/// bytes in front of every picture: AV1 has no start codes to know it by, and
/// neither of the others can begin so.
pub const AV1: u32 = 0x4252_0002;

enum Job {
    /// The sets of our own that are offered.
    Start(Vec<u32>),
    Data(Vec<u8>),
    Close,
}

/// Stands for the graphics channel in the session and only passes on what comes.
pub struct Inlet(UnboundedSender<(u32, Job)>, Vec<u32>);

ironrdp_core::impl_as_any!(Inlet);

impl Inlet {
    /// Tell a host of BreezeRDP that HEVC can be shown here.
    pub fn with_hevc(self, yes: bool) -> Self {
        self.with(HEVC, yes)
    }
    /// And AV1.
    pub fn with_av1(self, yes: bool) -> Self {
        self.with(AV1, yes)
    }
    fn with(mut self, set: u32, yes: bool) -> Self {
        self.1.extend(yes.then_some(set));
        self
    }
    fn put(&self, id: u32, job: Job) {
        // Without a painter the session is over.
        let _ = self.0.send((id, job));
    }
}

impl DvcProcessor for Inlet {
    fn channel_name(&self) -> &str {
        ironrdp_egfx::CHANNEL_NAME
    }
    fn start(&mut self, id: u32) -> PduResult<Vec<DvcMessage>> {
        self.put(id, Job::Start(self.1.clone()));
        Ok(Vec::new())
    }
    fn process(&mut self, id: u32, payload: &[u8]) -> PduResult<Vec<DvcMessage>> {
        self.put(id, Job::Data(payload.to_vec()));
        Ok(Vec::new())
    }
    fn close(&mut self, id: u32) {
        self.put(id, Job::Close);
    }
}

impl DvcClientProcessor for Inlet {}

type Done = (Box<GraphicsPipelineClient>, u32, PduResult<Vec<DvcMessage>>);

enum State {
    Idle(Box<GraphicsPipelineClient>),
    Busy(JoinHandle<Done>),
    /// Only while it changes, and after a decoder that panicked.
    Gone,
}

pub struct Painter {
    state: State,
    inlet: UnboundedReceiver<(u32, Job)>,
    waiting: VecDeque<(u32, Job)>,
    /// Bytes in `waiting`.
    size: usize,
    /// At least this long between two acknowledgements.
    pace: Duration,
    /// Answers that wait for that, and when each may go.
    held: VecDeque<(Instant, DvcMessageBatch)>,
    last: Instant,
}

/// What one message of the server led to.
pub struct Painted {
    /// None: only an answer whose time has come.
    pub drawn: Option<CompositedGraphics>,
    pub answers: DvcMessageBatch,
}

impl Painter {
    pub fn new(graphics: GraphicsPipelineClient, pace: Duration) -> (Self, Inlet) {
        let (put, inlet) = unbounded_channel();
        let painter = Self {
            state: State::Idle(Box::new(graphics)),
            inlet,
            waiting: VecDeque::new(),
            size: 0,
            pace,
            held: VecDeque::new(),
            last: Instant::now(),
        };
        (painter, Inlet(put, Vec::new()))
    }

    fn collect(&mut self) {
        while let Ok((id, job)) = self.inlet.try_recv() {
            if let Job::Data(data) = &job {
                self.size += data.len();
            }
            self.waiting.push_back((id, job));
        }
    }

    /// Whether more may be read from the line.
    pub fn room(&mut self) -> bool {
        self.collect();
        self.size < MOST
    }

    /// Leave out what is not decoded yet.
    pub fn forget(&mut self) {
        self.collect();
        self.waiting.clear();
        self.size = 0;
    }

    /// Whether nothing waits or is being decoded.
    pub fn done(&mut self) -> bool {
        self.collect();
        self.waiting.is_empty() && matches!(self.state, State::Idle(_) | State::Gone)
    }

    /// The next message, decoded and drawn into `image`. Waits for ever when there
    /// is none. May be cancelled at any time.
    pub async fn next(&mut self, image: &mut DecodedImage) -> Result<Painted> {
        self.collect();
        if matches!(self.state, State::Idle(_))
            && let Some((id, job)) = self.waiting.pop_front()
            && let State::Idle(graphics) = std::mem::replace(&mut self.state, State::Gone)
        {
            if let Job::Data(data) = &job {
                self.size -= data.len();
            }
            self.state = State::Busy(spawn_blocking(move || work(graphics, id, job)));
        }
        let due = self.held.front().map(|(at, _)| *at);
        let done = tokio::select! {
            () = sleep_until(due.unwrap_or_else(Instant::now)), if due.is_some() => {
                let (_, answers) = self.held.pop_front().context("no answer waits")?;
                return Ok(Painted { drawn: None, answers });
            }
            done = async {
                match &mut self.state {
                    State::Busy(task) => task.await,
                    _ => std::future::pending().await,
                }
            } => done,
        };
        self.state = State::Gone;
        let (mut graphics, id, answers) = done?;
        let drawn = composite_graphics_pipeline(&mut graphics, image)?;
        self.state = State::Idle(graphics);
        self.collect();
        let mut answers = answers?;
        let mut shown = false;
        for answer in &mut answers {
            shown |= tell_depth(answer, self.size)?;
        }
        let answers = encode_dvc_messages(id, answers, ironrdp_svc::ChannelFlags::empty())?;
        let mut answers = DvcMessageBatch::try_new(id, answers)?;
        let now = Instant::now();
        if shown {
            self.last = now.max(self.last + self.pace);
        }
        if shown && self.last > now {
            let none = DvcMessageBatch::try_new(id, Vec::new())?;
            let answers = std::mem::replace(&mut answers, none);
            self.held.push_back((self.last, answers));
        }
        Ok(Painted {
            drawn: Some(drawn),
            answers,
        })
    }
}

/// IronRDP acknowledges a picture without saying how much still waits. The
/// server sends less when it knows. True: it was such an answer.
fn tell_depth(answer: &mut DvcMessage, waiting: usize) -> Result<bool> {
    let bytes = ironrdp_core::encode_vec(answer.as_ref())?;
    if let Ok(GfxPdu::FrameAcknowledge(mut ack)) = ironrdp_core::decode(&bytes) {
        ack.queue_depth = QueueDepth::from_u32(waiting.try_into()?);
        *answer = Box::new(GfxPdu::FrameAcknowledge(ack));
        return Ok(true);
    }
    Ok(false)
}

/// Put our own sets into the offer.
fn offer(answers: Vec<DvcMessage>, sets: &[u32]) -> Vec<DvcMessage> {
    let more = |answer: DvcMessage| -> DvcMessage {
        let Ok(bytes) = ironrdp_core::encode_vec(&*answer) else {
            return answer;
        };
        let Ok(GfxPdu::CapabilitiesAdvertise(mut offer)) = ironrdp_core::decode(&bytes) else {
            return answer;
        };
        offer.1.extend(sets.iter().map(|&set| RawCapabilitySet {
            version: CapabilityVersion(set),
            data: Vec::new(),
        }));
        Box::new(GfxPdu::CapabilitiesAdvertise(offer))
    };
    answers.into_iter().map(more).collect()
}

fn work(mut graphics: Box<GraphicsPipelineClient>, id: u32, job: Job) -> Done {
    let answers = match job {
        Job::Start(sets) if sets.is_empty() => graphics.start(id),
        Job::Start(sets) => graphics.start(id).map(|answers| offer(answers, &sets)),
        Job::Data(data) => graphics.process(id, &data),
        Job::Close => {
            graphics.close(id);
            Ok(Vec::new())
        }
    };
    (graphics, id, answers)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ironrdp_egfx::{
        client::GraphicsPipelineHandler,
        pdu::{CapabilitySet, EndFramePdu, FrameAcknowledgePdu},
    };
    use tokio::time::{sleep, timeout};

    /// Takes long, as a large picture does.
    struct Slow;
    impl GraphicsPipelineHandler for Slow {
        fn capabilities(&self) -> Vec<CapabilitySet> {
            std::thread::sleep(Duration::from_millis(400));
            Vec::new()
        }
    }

    #[test]
    fn our_own_sets_are_offered_only_when_asked() {
        let offered = |hevc, av1| {
            let graphics = GraphicsPipelineClient::new(Box::new(Slow), None);
            let (mut painter, inlet) = Painter::new(graphics, Duration::ZERO);
            let mut inlet = inlet.with_hevc(hevc).with_av1(av1);
            inlet.start(7).unwrap();
            painter.collect();
            let (id, job) = painter.waiting.pop_front().unwrap();
            let State::Idle(graphics) = std::mem::replace(&mut painter.state, State::Gone) else {
                panic!("busy");
            };
            let answers = work(graphics, id, job).2.unwrap();
            let bytes = ironrdp_core::encode_vec(answers[0].as_ref()).unwrap();
            let Ok(GfxPdu::CapabilitiesAdvertise(offer)) = ironrdp_core::decode(&bytes) else {
                panic!("no offer");
            };
            let sets: Vec<u32> = offer.1.iter().map(|set| set.version.0).collect();
            sets
        };
        assert_eq!(offered(false, false), Vec::<u32>::new());
        assert_eq!(offered(true, false), [HEVC]);
        assert_eq!(offered(false, true), [AV1]);
        assert_eq!(offered(true, true), [HEVC, AV1]);
    }

    #[test]
    fn an_acknowledgement_says_how_much_still_waits() {
        let ack = FrameAcknowledgePdu {
            queue_depth: QueueDepth::Unavailable,
            frame_id: 5,
            total_frames_decoded: 9,
        };
        let mut answer: DvcMessage = Box::new(GfxPdu::FrameAcknowledge(ack.clone()));
        assert!(tell_depth(&mut answer, 70_000).unwrap());
        let bytes = ironrdp_core::encode_vec(answer.as_ref()).unwrap();
        let told = FrameAcknowledgePdu {
            queue_depth: QueueDepth::AvailableBytes(70_000),
            ..ack
        };
        let read: GfxPdu = ironrdp_core::decode(&bytes).unwrap();
        assert_eq!(read, GfxPdu::FrameAcknowledge(told));
    }

    // One thread, so whatever blocks it blocks the clock too.
    #[tokio::test]
    async fn a_slow_picture_holds_up_nothing_else() {
        let (mut painter, mut inlet) = Painter::new(
            GraphicsPipelineClient::new(Box::new(Slow), None),
            Duration::ZERO,
        );
        let format = ironrdp_server::PixelFormat::RgbA32;
        let mut image = DecodedImage::new(format, 64, 64);
        assert!(painter.done());
        assert!(inlet.start(7).unwrap().is_empty());
        inlet.process(7, &vec![0; MOST]).unwrap();
        assert!(!painter.done() && !painter.room());
        for _ in 0..5 {
            // Cancelled each time, and not lost.
            let next = timeout(Duration::from_millis(20), painter.next(&mut image));
            assert!(next.await.is_err());
            sleep(Duration::from_millis(1)).await;
        }
        let first = painter.next(&mut image).await.unwrap();
        assert_eq!(first.answers.channel_id(), 7);
        assert_eq!(first.answers.messages().len(), 1);
        painter.forget();
        assert!(painter.done() && painter.room());
    }

    #[tokio::test]
    async fn the_data_saver_confirms_slowly_and_draws_at_once() {
        let pace = Duration::from_millis(100);
        let (mut painter, mut inlet) =
            Painter::new(GraphicsPipelineClient::new(Box::new(Slow), None), pace);
        let mut image = DecodedImage::new(ironrdp_server::PixelFormat::RgbA32, 64, 64);
        for frame_id in 0..5 {
            let end = GfxPdu::EndFrame(EndFramePdu { frame_id });
            let end = ironrdp_core::encode_vec(&end).unwrap();
            let end = ironrdp_graphics::zgfx::wrap_uncompressed(&end);
            inlet.process(7, &end).unwrap();
        }
        let started = Instant::now();
        let (mut drawn, mut confirmed) = (0, 0);
        while confirmed < 5 {
            let next = painter.next(&mut image).await.unwrap();
            drawn += usize::from(next.drawn.is_some());
            confirmed += next.answers.messages().len();
            assert!(started.elapsed() >= pace * (confirmed as u32).saturating_sub(1));
            assert!(confirmed < 3 || drawn == 5);
        }
        assert!(painter.done());
    }
}
