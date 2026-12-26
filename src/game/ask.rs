//! The viewer's end of the channel for tickets.
use super::{
    link::{LATER, LONGEST, NAME, NO, PACKET, Raw, STATE, VERSION},
    pipe::{Pipe, ROOM},
    ticket::Ticket,
};
use anyhow::{Result, bail};
use ironrdp_core::impl_as_any;
use ironrdp_dvc::{
    DvcClientProcessor, DvcMessage, DvcMessageBatch, DvcProcessor, encode_dvc_messages,
};
use ironrdp_pdu::PduResult;
use ironrdp_svc::ChannelFlags;
use std::{collections::VecDeque, sync::Arc};
use tokio::sync::mpsc::{Receiver, Sender, channel};

/// The viewer's questions: does a program fill the screen?
pub const FULL: [u8; 1] = [STATE];
/// And a ticket for a viewer that knows these formats, see `Codec`.
pub fn ticket_for(formats: u8) -> [u8; 2] {
    [VERSION, formats]
}

pub enum Answer {
    Ticket(Ticket),
    /// The screen cannot be filmed right now. Ask again in a moment.
    Later,
    /// Whether a program fills the screen.
    Full(bool),
}

#[derive(Default)]
pub struct Ask {
    channel: Option<u32>,
    answers: VecDeque<Vec<u8>>,
    /// For the connection inside this channel, if there is one.
    packets: Option<Sender<Vec<u8>>>,
}

impl_as_any!(Ask);
impl DvcClientProcessor for Ask {}
impl DvcProcessor for Ask {
    fn channel_name(&self) -> &str {
        NAME
    }
    fn max_message_size(&self) -> Option<usize> {
        Some(LONGEST)
    }
    fn start(&mut self, channel: u32) -> PduResult<Vec<DvcMessage>> {
        *self = Self {
            channel: Some(channel),
            ..Self::default()
        };
        Ok(Vec::new())
    }
    fn process(&mut self, _: u32, message: &[u8]) -> PduResult<Vec<DvcMessage>> {
        if message.first() != Some(&PACKET) {
            // Nobody has asked for so many.
            self.answers.truncate(7);
            self.answers.push_back(message.to_vec());
        } else if let Some(packets) = &self.packets {
            let _ = packets.try_send(message.to_vec());
        }
        Ok(Vec::new())
    }
    fn close(&mut self, _: u32) {
        *self = Self::default();
    }
}

impl Ask {
    /// None: the other computer does not offer game mode.
    pub fn say(&self, message: Vec<u8>) -> Option<Result<DvcMessageBatch>> {
        let channel = self.channel?;
        let message: DvcMessage = Box::new(Raw(message));
        let messages = encode_dvc_messages(channel, vec![message], ChannelFlags::empty());
        Some(
            messages
                .map_err(Into::into)
                .and_then(|m| Ok(DvcMessageBatch::try_new(channel, m)?)),
        )
    }

    pub fn answer(&mut self) -> Option<Result<Answer>> {
        self.answers.pop_front().map(|answer| match answer[..] {
            [NO, ref why @ ..] => bail!(
                "The other computer cannot do game mode now: {}",
                String::from_utf8_lossy(why)
            ),
            [LATER, ..] => Ok(Answer::Later),
            [STATE, full] => Ok(Answer::Full(full != 0)),
            _ => Ticket::read(&answer).map(Answer::Ticket),
        })
    }

    /// For a ticket without a port. The second one returns what to `say`.
    pub fn pipe(&mut self) -> (Arc<Pipe>, Receiver<Vec<u8>>) {
        let (go, out) = channel(ROOM);
        let (pipe, packets) = Pipe::new(go);
        self.packets = Some(packets);
        (pipe, out)
    }
}
