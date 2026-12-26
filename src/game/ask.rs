//! The viewer's end of the channel for tickets.
use super::{
    link::{H264, LONGEST, NAME, NO, Raw, VERSION},
    wire::Ticket,
};
use anyhow::{Result, bail};
use ironrdp_core::impl_as_any;
use ironrdp_dvc::{
    DvcClientProcessor, DvcMessage, DvcMessageBatch, DvcProcessor, encode_dvc_messages,
};
use ironrdp_pdu::PduResult;
use ironrdp_svc::ChannelFlags;

#[derive(Default)]
pub struct Ask {
    channel: Option<u32>,
    answer: Option<Vec<u8>>,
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
        self.channel = Some(channel);
        Ok(Vec::new())
    }
    fn process(&mut self, _: u32, message: &[u8]) -> PduResult<Vec<DvcMessage>> {
        self.answer = Some(message.to_vec());
        Ok(Vec::new())
    }
    fn close(&mut self, _: u32) {
        self.channel = None;
    }
}

impl Ask {
    /// None: the other computer does not offer game mode.
    pub fn question(&mut self) -> Option<Result<DvcMessageBatch>> {
        self.answer = None;
        let channel = self.channel?;
        let question: DvcMessage = Box::new(Raw(vec![VERSION, H264]));
        let messages = encode_dvc_messages(channel, vec![question], ChannelFlags::empty());
        Some(
            messages
                .map_err(Into::into)
                .and_then(|m| Ok(DvcMessageBatch::try_new(channel, m)?)),
        )
    }

    pub fn ticket(&mut self) -> Option<Result<Ticket>> {
        self.answer.take().map(|answer| match answer[..] {
            [NO] => bail!("The other computer cannot do game mode now. Its window says why."),
            _ => Ticket::read(&answer),
        })
    }
}
