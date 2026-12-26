//! Game mode: pictures from the encoder of one computer to the decoder of the
//! other with as little delay as the line allows. Runs beside the RDP session,
//! which signs in and hands out the ticket. See `wire` for what is sent.
//!
//! `send`, `recv` and `rate` have no clock and no socket of their own: the
//! caller passes the time in, so the tests run them on a simulated line.
mod ask;
#[cfg_attr(not(windows), allow(dead_code))]
mod auto;
mod camera;
mod codec;
mod ear;
mod gate;
mod grip;
mod hands;
mod head;
mod kept;
mod key;
mod least;
mod line;
mod link;
mod loss;
mod numbers;
mod open;
mod order;
mod pace;
mod pieces;
mod pipe;
mod press;
mod queue;
mod quic;
mod quiet;
mod rate;
mod recv;
mod run;
mod send;
mod size;
mod sound;
#[cfg_attr(not(windows), allow(dead_code))]
mod stay;
mod talk;
#[cfg(test)]
pub mod tests;
mod ticket;
pub mod trace;
mod trips;
#[cfg(windows)]
mod win;
mod wire;
mod word;

pub use ask::{Answer, Ask, FULL, ticket_for};
pub use camera::Camera;
pub use codec::Codec;
pub use gate::Gate;
pub use pipe::Pipe;
#[cfg(windows)]
pub use win::{Game, Label, Pane, Visit, Wish, camera, check, moved, session};
