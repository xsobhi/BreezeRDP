//! What the other computer plays. The backend decodes Opus, AAC, ADPCM and PCM,
//! plays from 65 ms on, and what piles up beyond need is left out, so sound that
//! came late once does not stay late.
// shortcut: only on Windows, other systems would need their sound headers for
// the build; widen the dependency when a viewer for them is wanted.
use crate::game::trace::{Step, count};
use ironrdp_connector::ClientConnector;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_rdpdr::{NoopRdpdrBackend, Rdpdr};
use ironrdp_rdpsnd::client::{Clock, Rdpsnd, RdpsndClientHandler, RdpsndDvcState};
use ironrdp_rdpsnd::pdu::{AudioFormat, AudioFormatFlags, PitchPdu, VolumePdu};
use std::{
    borrow::Cow,
    time::{Duration, Instant},
};

// One of the three is left after the choice of the system.
#[allow(clippy::needless_return)]
fn speaker() -> Option<Box<dyn RdpsndClientHandler>> {
    #[cfg(all(windows, not(test)))]
    {
        use ironrdp_rdpsnd_native::cpal::{PlaybackConfig, RdpsndBackend};
        return Some(Box::new(Short::new(RdpsndBackend::with_config(
            PlaybackConfig {
                latency: START,
                ..Default::default()
            },
        ))));
    }
    #[cfg(test)]
    return Some(Box::new(tests::Ear::default()));
    #[cfg(not(any(windows, test)))]
    None
}

/// Ready to play when sound starts, and again after a gap: three pieces of
/// Windows (23 ms) or two of our host (60 ms). One alone would run dry.
const START: Duration = Duration::from_millis(65);
/// What must stay ready when pieces are left out, and at most after gaps.
const RESERVE: Duration = Duration::from_millis(40);
/// More than the last gap would have needed.
const MARGIN: Duration = Duration::from_millis(10);
const MOST: Duration = Duration::from_millis(240);
const LOOK: Duration = Duration::from_millis(500);
const CALM: Duration = Duration::from_secs(30);

/// Keeps the queue before the speaker short. The backend starts playing with
/// all that came while the device opened, and works off such a backlog at 0.5 %
/// only. What stood there for half a second without being needed is delay, so
/// that much is left out. A line with gaps gets more reserve for a while.
#[derive(Debug)]
struct Short<S> {
    speaker: S,
    reserve: Duration,
    /// Since when there was no gap.
    calm: Option<Instant>,
    /// When the last piece came, and what was ready with it.
    last: Option<(Instant, Duration)>,
    /// Since when, and the least that was ready when a piece came.
    least: Option<(Instant, Duration)>,
    /// How many pieces to leave out.
    skip: u32,
}

impl<S: RdpsndClientHandler> Short<S> {
    #[cfg_attr(not(any(windows, test)), allow(dead_code))]
    fn new(speaker: S) -> Self {
        Self {
            speaker,
            reserve: RESERVE,
            calm: None,
            last: None,
            least: None,
            skip: 0,
        }
    }

    /// A piece comes while this much is ready. True: leave it out.
    fn spare(&mut self, now: Instant, ready: Duration) -> bool {
        if let Some((at, had)) = self.last {
            let since = now - at;
            // With less than this it may not have played yet. Longer is a pause
            // in what is played, not a gap.
            if had >= START && since > had && since < Duration::from_secs(1) {
                self.reserve = (self.reserve + (since - had) + MARGIN).min(MOST);
                self.calm = Some(now);
                self.least = None;
            }
        }
        if now - *self.calm.get_or_insert(now) > CALM {
            self.reserve = (self.reserve * 3 / 4).max(RESERVE);
            self.calm = Some(now);
        }
        let (_, least) = self.least.get_or_insert((now, ready));
        *least = ready.min(*least);
        let skipped = self.skip > 0;
        self.skip = self.skip.saturating_sub(1);
        skipped
    }

    /// The piece is in, and this much is ready now.
    fn added(&mut self, now: Instant, before: Duration, ready: Duration) {
        self.last = Some((now, ready));
        let piece = ready.saturating_sub(before).as_millis();
        if let Some((since, least)) = self.least
            && now - since >= LOOK
            && piece > 0
        {
            self.skip = (least.saturating_sub(self.reserve).as_millis() / piece) as u32;
            self.least = None;
        }
    }
}

impl<S: RdpsndClientHandler> RdpsndClientHandler for Short<S> {
    fn get_flags(&self) -> AudioFormatFlags {
        self.speaker.get_flags()
    }
    fn get_formats(&self) -> &[AudioFormat] {
        self.speaker.get_formats()
    }
    fn choose_formats(&self, offered: &[AudioFormat]) -> Vec<AudioFormat> {
        self.speaker.choose_formats(offered)
    }
    fn wave(&mut self, format: &AudioFormat, at: u32, data: Cow<'_, [u8]>) {
        count(Step::Sound);
        let (now, before) = (Instant::now(), self.speaker.playback_latency());
        let spare = self.spare(now, before);
        if !spare {
            self.speaker.wave(format, at, data);
            self.added(now, before, self.speaker.playback_latency());
        }
    }
    fn playback_latency(&self) -> Duration {
        self.speaker.playback_latency()
    }
    fn set_volume(&mut self, volume: VolumePdu) {
        self.speaker.set_volume(volume);
    }
    fn set_pitch(&mut self, pitch: PitchPdu) {
        self.speaker.set_pitch(pitch);
    }
    fn close(&mut self) {
        (self.last, self.least, self.skip) = (None, None, 0);
        self.speaker.close();
    }
}

fn clock() -> Clock {
    let start = Instant::now();
    Box::new(move || start.elapsed())
}

/// Whether this viewer can play anything.
pub const HERE: bool = cfg!(any(windows, test));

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
            count(Step::Sound);
            let mut heard = HEARD.lock().unwrap();
            // The by-hand tests run for long.
            if heard.len() < 1000 {
                heard.push((format.format, data.to_vec()));
            }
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

    /// A minute of 60 ms pieces and what is ready with each. `late` moves some.
    /// Like the backend, the speaker starts with 65 ms, also after a gap.
    fn play(mut ready: u64, late: impl Fn(u64) -> u64) -> Vec<(u64, u64)> {
        let (mut short, start) = (Short::new(Ear::default()), Instant::now());
        let (mut clock, mut playing, mut list) = (0, true, Vec::new());
        for n in 0..1000 {
            let at = (n * 60 + late(n)).max(clock);
            if playing {
                ready = ready.saturating_sub(at - clock);
            }
            clock = at;
            let (now, ms) = (start + Duration::from_millis(at), Duration::from_millis);
            playing &= ready > 0;
            if !short.spare(now, ms(ready)) {
                short.added(now, ms(ready), ms(ready + 60));
                ready += 60;
            }
            playing |= ready >= START.as_millis() as u64;
            list.push((at, ready));
        }
        list
    }

    #[test]
    fn a_backlog_is_left_out_and_gaps_get_a_reserve() {
        // 300 ms came while the device opened, on a line that is even.
        let list = play(300, |_| 0);
        assert!(list.iter().all(|(at, ready)| *at < 700 || *ready <= 180));
        assert!(list.iter().all(|(_, ready)| *ready >= 100));
        // Of ten pieces three come 200 ms late: gaps at first only.
        let list = play(100, |n| if n % 10 < 3 { 200 } else { 0 });
        let gaps = |from| list.iter().filter(|p| p.0 > from && p.1 <= 60).count();
        assert!(
            gaps(0) < 12 && gaps(5000) == 0,
            "{} {}",
            gaps(0),
            gaps(5000)
        );
        assert!(list.iter().all(|(_, ready)| *ready < 600));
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
