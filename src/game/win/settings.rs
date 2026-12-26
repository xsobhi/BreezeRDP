//! What an encoder is told before and between pictures. The order and the types
//! of the values follow what punktfunk found out about the makers' encoders, see
//! THIRD-PARTY.md.
use super::{
    list::format,
    media::{self, two},
};
use crate::game::{Codec, size::Size};
use anyhow::Result;
use std::collections::BTreeSet;
use windows::{
    Win32::{Media::MediaFoundation::*, System::Variant::VARIANT},
    core::GUID,
};

pub struct Settings {
    pub api: ICodecAPI,
    pub codec: Codec,
    pub size: Size,
    pub bitrate: u32,
    /// Not every encoder knows every setting.
    pub refused: BTreeSet<&'static str>,
}

impl Settings {
    /// `value` must have exactly the type from Microsoft's list, or some encoders
    /// ignore it without a word.
    fn set(&mut self, name: &'static str, key: &GUID, value: impl Into<VARIANT>) -> bool {
        let done = unsafe { self.api.SetValue(key, &value.into()) }.is_ok();
        if !done {
            self.refused.insert(name);
        }
        done
    }

    /// Before the formats are set.
    pub fn first(&mut self, intel: bool) {
        // Intel's keep the first bitrate for good if it is to be constant, and
        // still say yes to every new one. With average and peak alike they follow.
        let mode = if intel {
            eAVEncCommonRateControlMode_PeakConstrainedVBR
        } else {
            eAVEncCommonRateControlMode_CBR
        };
        self.set(
            "steady bitrate",
            &CODECAPI_AVEncCommonRateControlMode,
            mode.0 as u32,
        );
        self.set("low delay", &CODECAPI_AVLowLatencyMode, true);
        let none = 0u32;
        self.set(
            "no pictures out of order",
            &CODECAPI_AVEncMPVDefaultBPictureCount,
            none,
        );
        let remote = eAVScenarioInfo_DisplayRemoting.0 as u32;
        self.set("remote display", &CODECAPI_AVScenarioInfo, remote);
        if self.codec == Codec::H264 {
            self.set("CABAC", &CODECAPI_AVEncH264CABACEnable, true);
        }
        // Key pictures only when asked for.
        self.set("no key pictures", &CODECAPI_AVEncMPVGOPSize, u32::MAX);
        self.bitrate();
    }

    /// For Windows' own encoder. In its usual low effort it makes pictures many
    /// times too large when the bits are few for what moves.
    pub fn effort(&mut self) {
        self.set("effort", &CODECAPI_AVEncCommonQualityVsSpeed, 80u32);
    }

    pub fn bitrate(&mut self) -> bool {
        let bits = self.bitrate;
        let done = self.set("bitrate", &CODECAPI_AVEncCommonMeanBitRate, bits);
        self.set("highest bitrate", &CODECAPI_AVEncCommonMaxBitRate, bits);
        // Two pictures' worth: room for a large change, no long wait after it.
        let room = bits / self.size.fps.max(1) * 2;
        self.set("buffer size", &CODECAPI_AVEncCommonBufferSize, room);
        done
    }

    /// The next picture is to stand on its own.
    pub fn key(&mut self) {
        let yes = 1u32;
        self.set(
            "key picture on request",
            &CODECAPI_AVEncVideoForceKeyFrame,
            yes,
        );
    }

    pub fn output(&self) -> Result<IMFMediaType> {
        let output = self.describe(&format(self.codec))?;
        let profile = match self.codec {
            Codec::H264 => eAVEncH264VProfile_High.0,
            Codec::Hevc => eAVEncH265VProfile_Main_420_8.0,
            Codec::Av1 => eAVEncAV1VProfile_Main_420_8.0,
        };
        unsafe {
            output.SetUINT32(&MF_MT_AVG_BITRATE, self.bitrate)?;
            output.SetUINT32(&MF_MT_MPEG2_PROFILE, profile as u32)?;
        }
        Ok(output)
    }

    pub fn input(&self) -> Result<IMFMediaType> {
        self.describe(&MFVideoFormat_NV12)
    }

    fn describe(&self, format: &GUID) -> Result<IMFMediaType> {
        let kind = media::video(format)?;
        let Size { width, height, fps } = self.size;
        unsafe {
            kind.SetUINT64(&MF_MT_FRAME_SIZE, two(width, height))?;
            kind.SetUINT64(&MF_MT_FRAME_RATE, two(fps, 1))?;
            kind.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, two(1, 1))?;
            for (key, value) in [
                (&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0),
                (&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0),
                (&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0),
                (&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709.0),
                (&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0),
            ] {
                kind.SetUINT32(key, value as u32)?;
            }
        }
        Ok(kind)
    }
}
