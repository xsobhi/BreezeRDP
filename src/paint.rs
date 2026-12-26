//! Pictures of the graphics channel are decoded beside the connection. A large one
//! takes a slow computer a tenth of a second, and behind it on the same line wait
//! sound and the answers to what a person does.
use anyhow::Result;
use ironrdp_dvc::{
    DvcClientProcessor, DvcMessage, DvcMessageBatch, DvcProcessor, encode_dvc_messages,
};
use ironrdp_egfx::{
    client::GraphicsPipelineClient,
    pdu::{GfxPdu, QueueDepth},
};
use ironrdp_pdu::PduResult;
use ironrdp_session::{CompositedGraphics, composite_graphics_pipeline, image::DecodedImage};
use std::collections::VecDeque;
use tokio::{
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::{JoinHandle, spawn_blocking},
};

/// Above this the line has to wait. The server stops long before, because it gets
/// no acknowledgement for a picture that still waits here.
const MOST: usize = 64 << 20;

enum Job {
    Start,
    Data(Vec<u8>),
    Close,
}

/// Stands for the graphics channel in the session and only passes on what comes.
pub struct Inlet(UnboundedSender<(u32, Job)>);

ironrdp_core::impl_as_any!(Inlet);

impl Inlet {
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
        self.put(id, Job::Start);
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
}

/// What one message of the server led to.
pub struct Painted {
    pub drawn: CompositedGraphics,
    pub answers: DvcMessageBatch,
}

impl Painter {
    pub fn new(graphics: GraphicsPipelineClient) -> (Self, Inlet) {
        let (put, inlet) = unbounded_channel();
        let painter = Self {
            state: State::Idle(Box::new(graphics)),
            inlet,
            waiting: VecDeque::new(),
            size: 0,
        };
        (painter, Inlet(put))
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
        let State::Busy(task) = &mut self.state else {
            return std::future::pending().await;
        };
        let done = task.await;
        self.state = State::Gone;
        let (mut graphics, id, answers) = done?;
        let drawn = composite_graphics_pipeline(&mut graphics, image)?;
        self.state = State::Idle(graphics);
        self.collect();
        let mut answers = answers?;
        for answer in &mut answers {
            tell_depth(answer, self.size)?;
        }
        let answers = encode_dvc_messages(id, answers, ironrdp_svc::ChannelFlags::empty())?;
        let answers = DvcMessageBatch::try_new(id, answers)?;
        Ok(Painted { drawn, answers })
    }
}

/// IronRDP acknowledges a picture without saying how much still waits. The
/// server sends less when it knows.
fn tell_depth(answer: &mut DvcMessage, waiting: usize) -> Result<()> {
    let bytes = ironrdp_core::encode_vec(answer.as_ref())?;
    if let Ok(GfxPdu::FrameAcknowledge(mut ack)) = ironrdp_core::decode(&bytes) {
        ack.queue_depth = QueueDepth::from_u32(waiting.try_into()?);
        *answer = Box::new(GfxPdu::FrameAcknowledge(ack));
    }
    Ok(())
}

fn work(mut graphics: Box<GraphicsPipelineClient>, id: u32, job: Job) -> Done {
    let answers = match job {
        Job::Start => graphics.start(id),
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
        pdu::{CapabilitySet, FrameAcknowledgePdu},
    };
    use std::time::Duration;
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
    fn an_acknowledgement_says_how_much_still_waits() {
        let ack = FrameAcknowledgePdu {
            queue_depth: QueueDepth::Unavailable,
            frame_id: 5,
            total_frames_decoded: 9,
        };
        let mut answer: DvcMessage = Box::new(GfxPdu::FrameAcknowledge(ack.clone()));
        tell_depth(&mut answer, 70_000).unwrap();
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
        let (mut painter, mut inlet) =
            Painter::new(GraphicsPipelineClient::new(Box::new(Slow), None));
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
}
