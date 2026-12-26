//! BBR with a floor. It takes one lost packet of sixteen for a full line, and
//! on short slow lines it then stays far below what fits. As much as a new TCP
//! connection sends at once may always be under way, spread over a round trip.
use noq_proto::{
    RttEstimator,
    congestion::{Bbr3Config, Controller, ControllerFactory, ControllerMetrics},
};
use std::{
    any::Any,
    sync::Arc,
    time::{Duration, Instant},
};

const LEAST: u64 = 20_000;

#[derive(Debug)]
pub struct Floor;

#[derive(Debug)]
struct Kept {
    inner: Box<dyn Controller>,
    rtt: Duration,
    /// Nothing gets through at all: then BBR alone decides.
    dead: bool,
}

impl ControllerFactory for Floor {
    fn build(self: Arc<Self>, now: Instant, mtu: u16) -> Box<dyn Controller> {
        let inner = Arc::new(Bbr3Config::default()).build(now, mtu);
        Box::new(Kept {
            inner,
            rtt: Duration::from_millis(100),
            dead: false,
        })
    }
}

impl Controller for Kept {
    fn on_sent(&mut self, now: Instant, bytes: u64, pn: u64) {
        self.inner.on_sent(now, bytes, pn);
    }
    fn on_packet_sent(&mut self, now: Instant, bytes: u16, pn: u64) {
        self.inner.on_packet_sent(now, bytes, pn);
    }
    fn on_cwnd_limited(&mut self) {
        self.inner.on_cwnd_limited();
    }
    fn on_ack(
        &mut self,
        now: Instant,
        sent: Instant,
        bytes: u64,
        pn: u64,
        app: bool,
        rtt: &RttEstimator,
    ) {
        (self.rtt, self.dead) = (rtt.get(), false);
        self.inner.on_ack(now, sent, bytes, pn, app, rtt);
    }
    fn on_end_acks(&mut self, now: Instant, in_flight: u64, app: bool, pn: Option<u64>) {
        self.inner.on_end_acks(now, in_flight, app, pn);
    }
    fn on_congestion_event(
        &mut self,
        now: Instant,
        sent: Instant,
        dead: bool,
        ecn: bool,
        lost: u64,
        pn: u64,
    ) {
        self.dead |= dead;
        self.inner
            .on_congestion_event(now, sent, dead, ecn, lost, pn);
    }
    fn on_packet_lost(&mut self, lost: u16, pn: u64, now: Instant) {
        self.inner.on_packet_lost(lost, pn, now);
    }
    fn on_spurious_congestion_event(&mut self) {
        self.inner.on_spurious_congestion_event();
    }
    fn on_mtu_update(&mut self, mtu: u16) {
        self.inner.on_mtu_update(mtu);
    }
    fn on_ack_frequency_update(&mut self, threshold: u64, delay: Duration) {
        self.inner.on_ack_frequency_update(threshold, delay);
    }
    fn window(&self) -> u64 {
        let floor = if self.dead { 0 } else { LEAST };
        self.inner.window().max(floor)
    }
    fn metrics(&self) -> ControllerMetrics {
        let mut m = self.inner.metrics();
        m.congestion_window = self.window();
        if !self.dead {
            let rate = (LEAST as f64 * 1.25 / self.rtt.as_secs_f64().max(0.001)) as u64;
            m.pacing_rate = m.pacing_rate.map(|r| r.max(rate));
        }
        m
    }
    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(Self {
            inner: self.inner.clone_box(),
            ..*self
        })
    }
    fn initial_window(&self) -> u64 {
        self.inner.initial_window()
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}
