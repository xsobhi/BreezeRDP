//! What the other computer plays. The backend decodes Opus, AAC, ADPCM and PCM,
//! keeps about 200 ms ready and throws away what piles up beyond that, so sound
//! that came late once does not stay late.
// shortcut: only Windows and Android (speaker.rs), other systems would need their
// sound headers for the build; widen when a viewer for them is wanted.
use ironrdp_connector::ClientConnector;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_rdpdr::{NoopRdpdrBackend, Rdpdr};
use ironrdp_rdpsnd::client::{Clock, Rdpsnd, RdpsndClientHandler, RdpsndDvcState};
use std::time::Instant;

// One of the three is left after the choice of the system.
#[allow(clippy::needless_return)]
fn speaker() -> Option<Box<dyn RdpsndClientHandler>> {
    #[cfg(all(windows, not(test)))]
    {
        use ironrdp_rdpsnd_native::cpal::{PlaybackConfig, RdpsndBackend};
        return Some(Box::new(RdpsndBackend::with_config(PlaybackConfig {
            // Sound shares the line with the picture and comes in pieces of
            // 60 ms from our host. Half of this had gaps.
            latency: std::time::Duration::from_millis(200),
            ..Default::default()
        })));
    }
    #[cfg(test)]
    return Some(Box::new(tests::Ear::default()));
    #[cfg(all(target_os = "android", not(test)))]
    return Some(Box::new(crate::speaker::Speaker::default()));
    #[cfg(not(any(windows, target_os = "android", test)))]
    None
}

fn clock() -> Clock {
    let start = Instant::now();
    Box::new(move || start.elapsed())
}

/// Whether this viewer can play anything.
pub const HERE: bool = cfg!(any(windows, target_os = "android", test));

/// The way of xrdp, of our host and of old Windows.
pub fn attach(machine: &mut ClientConnector) {
    if let Some(speaker) = speaker() {
        // Windows may want the channel for devices before it opens this one, so
        // FreeRDP always joins both. It announces no drive, printer or other device.
        machine.attach_static_channel(Rdpdr::new(Box::new(NoopRdpdrBackend), "BreezeRDP".into()));
        machine.attach_static_channel(Rdpsnd::new(speaker).with_clock(clock()));
    }
}

/// The way Windows tries first since version 8.
pub fn dynamic(channels: DrdynvcClient) -> DrdynvcClient {
    let Some(speaker) = speaker() else {
        return channels;
    };
    let state = RdpsndDvcState::new(speaker).with_clock(clock());
    channels
        .with_dynamic_channel(state.channel())
        .with_dynamic_channel(state.lossy_channel())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{auth, client, gfx_tests};
    use anyhow::{Context, Result};
    use ironrdp_rdpsnd::{
        pdu::{AudioFormat, PitchPdu, VolumePdu, WaveFormat},
        server::{NegotiatedFormat, RdpsndError},
    };
    use ironrdp_server::{
        RdpsndServerHandler, RdpsndServerMessage, RdpsndTransport, ServerEvent, ServerEventSender,
        SoundServerFactory,
    };
    use std::{
        borrow::Cow,
        sync::{Arc, Mutex},
        time::Duration,
    };
    use tokio::{net::TcpListener, sync::mpsc::UnboundedSender, time::timeout};

    static HEARD: Mutex<Vec<(WaveFormat, Vec<u8>)>> = Mutex::new(Vec::new());

    /// The list of our host, with Opus first.
    fn formats() -> Vec<AudioFormat> {
        let format = |format, rate, bytes, align, bits, data| AudioFormat {
            format,
            n_channels: 2,
            n_samples_per_sec: rate,
            n_avg_bytes_per_sec: bytes,
            n_block_align: align,
            bits_per_sample: bits,
            data,
        };
        let extra = Some(1017u16.to_le_bytes().to_vec());
        vec![
            format(WaveFormat::OPUS, 48_000, 192_000, 4, 16, None),
            format(WaveFormat::DVI_ADPCM, 22_050, 22_311, 1024, 4, extra),
            format(WaveFormat::PCM, 44_100, 176_400, 4, 16, None),
        ]
    }

    #[derive(Debug, Default)]
    pub struct Ear(Vec<AudioFormat>);
    impl RdpsndClientHandler for Ear {
        fn get_formats(&self) -> &[AudioFormat] {
            &self.0
        }
        fn choose_formats(&self, offered: &[AudioFormat]) -> Vec<AudioFormat> {
            offered.to_vec()
        }
        fn wave(&mut self, format: &AudioFormat, _: u32, data: Cow<'_, [u8]>) {
            HEARD.lock().unwrap().push((format.format, data.to_vec()));
        }
        fn set_volume(&mut self, _: VolumePdu) {}
        fn set_pitch(&mut self, _: PitchPdu) {}
        fn close(&mut self) {}
    }

    #[derive(Clone, Debug)]
    struct Music {
        sender: Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>,
        way: RdpsndTransport,
        formats: Vec<AudioFormat>,
    }
    impl ServerEventSender for Music {
        fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
            *self.sender.lock().unwrap() = Some(sender);
        }
    }
    impl SoundServerFactory for Music {
        fn build_backend(&self) -> Box<dyn RdpsndServerHandler> {
            Box::new(self.clone())
        }
        fn transport(&self) -> RdpsndTransport {
            self.way
        }
    }
    impl RdpsndServerHandler for Music {
        fn get_formats(&self) -> &[AudioFormat] {
            &self.formats
        }
        fn choose_format<'a>(
            &mut self,
            common: &'a [NegotiatedFormat],
        ) -> Option<&'a NegotiatedFormat> {
            common.first()
        }
        fn start(&mut self, _: &NegotiatedFormat) -> Result<(), Box<dyn RdpsndError>> {
            let sender = self.sender.lock().unwrap().clone().expect("a connection");
            for n in 0..3 {
                let wave = RdpsndServerMessage::Wave(vec![n; 480], u32::from(n) * 60);
                let _ = sender.send(ServerEvent::Rdpsnd(wave));
            }
            Ok(())
        }
        fn stop(&mut self) {}
    }

    /// Beside the graphics channel, over UDP and TCP, in the server's first choice.
    #[tokio::test]
    async fn sound_arrives_both_ways() -> Result<()> {
        for (way, udp) in [
            (RdpsndTransport::Static, false),
            (RdpsndTransport::Dynamic, false),
            (RdpsndTransport::Dynamic, true),
        ] {
            HEARD.lock().unwrap().clear();
            let own = auth::identity()?;
            let listener = TcpListener::bind("127.0.0.1:0").await?;
            let at = listener.local_addr()?;
            let music = Music {
                sender: Arc::default(),
                way,
                formats: formats(),
            };
            let desktop = gfx_tests::Desktop::default();
            let sound = Some(Box::new(music) as Box<dyn SoundServerFactory>);
            let mut server = gfx_tests::server(at, at, &desktop, &own, None, sound);
            let serve = async {
                let (tcp, _) = listener.accept().await?;
                anyhow::Ok(server.run_connection(tcp).await?)
            };
            let options = client::Options {
                sound: true,
                ..gfx_tests::options(at.port(), &own, udp)
            };
            let hear = async {
                let mut session = Box::pin(client::connect(options)).await?;
                while HEARD.lock().unwrap().len() < 3 {
                    let outputs = session.read().await?;
                    session.outputs(outputs).await?;
                }
                session.close().await
            };
            tokio::select! {
                result = Box::pin(serve) => result.context("The server ended first")?,
                result = timeout(Duration::from_secs(20), Box::pin(hear)) => result??,
            }
            let expected: Vec<_> = (0..3).map(|n| (WaveFormat::OPUS, vec![n; 480])).collect();
            assert_eq!(*HEARD.lock().unwrap(), expected, "{way:?}");
        }
        Ok(())
    }

    /// The real backend must know what our host offers.
    #[cfg(windows)]
    #[test]
    fn the_speaker_takes_the_formats_of_our_host() {
        let speaker = ironrdp_rdpsnd_native::cpal::RdpsndBackend::new();
        assert_eq!(speaker.choose_formats(&formats()), formats());
    }
}
