//! No window of QUIC's own.
use quinn::congestion;
use std::{any::Any, sync::Arc, time::Instant};

/// `rate` follows the line, by arrival times. QUIC's own window would halve on a
/// single lost packet and leave pictures waiting in its queue.
#[derive(Clone)]
pub struct Open;

impl congestion::Controller for Open {
    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: u64) {}
    fn on_mtu_update(&mut self, _: u16) {}
    fn window(&self) -> u64 {
        self.initial_window()
    }
    fn clone_box(&self) -> Box<dyn congestion::Controller> {
        Box::new(Self)
    }
    /// Above what quinn spaces out: `Sender` does that.
    fn initial_window(&self) -> u64 {
        1 << 40
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

impl congestion::ControllerFactory for Open {
    fn build(self: Arc<Self>, _: Instant, _: u16) -> Box<dyn congestion::Controller> {
        Box::new(Self)
    }
}
