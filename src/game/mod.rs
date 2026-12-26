//! Game mode: pictures from the encoder of one computer to the decoder of the
//! other with as little delay as the line allows. Runs beside the RDP session,
//! which signs in and hands out the ticket. See `wire` for what is sent.
//!
//! `send`, `recv` and `rate` have no clock and no socket of their own: the
//! caller passes the time in, so the tests run them on a simulated line.
mod ask;
mod gate;
mod head;
mod kept;
mod key;
mod least;
mod link;
mod loss;
mod numbers;
mod order;
mod pace;
mod pieces;
mod queue;
mod quic;
mod quiet;
mod rate;
mod recv;
mod run;
mod send;
mod size;
#[cfg(test)]
pub mod tests;
mod trips;
#[cfg(windows)]
mod win;
mod wire;

pub use ask::Ask;
pub use gate::{Camera, Gate};
#[cfg(windows)]
pub use win::{Game, Label, Pane, Visit, camera, check};
pub use wire::Ticket;
