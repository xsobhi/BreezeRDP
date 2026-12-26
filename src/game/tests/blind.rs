//! For `far`: H.264 is offered, but nobody looks at it.
use ironrdp_egfx::decode::{DecodedFrame, DecoderResult, H264Decoder, Yuv420Frame};

/// Takes every picture for grey, so that Windows sends what it sends to a viewer on
/// Windows. This one here has no H.264.
#[cfg_attr(windows, allow(dead_code))]
pub struct Blind;
impl H264Decoder for Blind {
    fn decode(&mut self, _: &[u8]) -> DecoderResult<DecodedFrame> {
        Ok(DecodedFrame::new(vec![90; 2560 * 1440 * 4], 2560, 1440))
    }
    fn decode_yuv420(&mut self, _: &[u8]) -> DecoderResult<Yuv420Frame> {
        let half = || vec![128; 1280 * 720];
        Yuv420Frame::new(
            2560,
            1440,
            vec![90; 2560 * 1440],
            2560,
            half(),
            half(),
            1280,
        )
    }
    fn supports_yuv420(&self) -> bool {
        true
    }
}
