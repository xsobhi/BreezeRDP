//! Game mode: pictures from the encoder of one computer to the decoder of the
//! other with as little delay as the line allows. Runs beside the RDP session,
//! which signs in and hands out the ticket. See `wire` for what is sent.
//!
//! `send`, `recv` and `rate` have no clock and no socket of their own: the
//! caller passes the time in, so the tests run them on a simulated line.
mod kept;
mod key;
mod least;
mod loss;
mod order;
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
mod tests;
mod trips;
mod wire;
