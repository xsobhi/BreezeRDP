//! Notices within seconds that UDP went silent under a desktop. The protocol
//! allows 16 s without a word, and a still desktop is silent too. So this asks:
//! a small redraw, requested over TCP, whose picture has to come over UDP.
use std::time::{Duration, Instant};

const QUIET: Duration = Duration::from_secs(1);
/// Between questions while someone types, or while one is open.
const AGAIN: Duration = Duration::from_millis(500);
/// Between questions to a desktop that nobody uses.
const IDLE: Duration = Duration::from_secs(5);
const ASKS: u32 = 3;
const PATIENCE: Duration = Duration::from_millis(1500);

#[derive(Debug, PartialEq)]
pub enum Act {
    Nothing,
    Ask,
    Lost,
}

pub struct Silence {
    heard: Instant,
    input: bool,
    /// First and last open question, and how many.
    asked: Option<(Instant, Instant, u32)>,
    /// The longest wait for an answer. None: this computer has not shown yet
    /// that it answers, so silence proves nothing.
    usual: Option<Duration>,
    /// TCP confirmed a question. Without that the whole line is gone, and
    /// signing in again would not help.
    arrived: bool,
}

impl Silence {
    pub fn new(now: Instant) -> Self {
        Self {
            heard: now,
            input: false,
            asked: None,
            usual: None,
            arrived: false,
        }
    }

    /// Anything came over UDP.
    pub fn heard(&mut self, now: Instant) {
        if let Some((first, ..)) = self.asked.take() {
            let wait = now - first;
            // A late answer comes from a computer that fell behind. That it
            // answers at all stays known.
            self.usual = if wait < self.deadline() {
                Some(self.usual.map_or(wait, |usual| usual.max(wait)))
            } else {
                self.usual.map(|_| PATIENCE)
            };
        }
        (self.heard, self.input, self.arrived) = (now, false, false);
    }

    pub fn input(&mut self) {
        self.input = true;
    }

    /// The watch paused: open questions are over, what it learned stays.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn rest(&mut self, now: Instant) {
        (self.heard, self.asked, self.input, self.arrived) = (now, None, false, false);
    }

    fn deadline(&self) -> Duration {
        PATIENCE + 2 * self.usual.unwrap_or(PATIENCE)
    }

    /// `clear`: whether the other side confirmed all that went out on TCP.
    pub fn next(&mut self, now: Instant, clear: impl FnOnce() -> bool) -> Act {
        let Some((first, last, count)) = self.asked else {
            let wait = if self.input { QUIET } else { IDLE };
            if now - self.heard < wait {
                return Act::Nothing;
            }
            self.asked = Some((now, now, 1));
            return Act::Ask;
        };
        if count < ASKS {
            if now - last < AGAIN {
                return Act::Nothing;
            }
            self.asked = Some((first, now, count + 1));
            return Act::Ask;
        }
        self.arrived = self.arrived || clear();
        if self.usual.is_some() && self.arrived && now - first >= self.deadline() {
            return Act::Lost;
        }
        Act::Nothing
    }
}

/// Bytes on their way that the other side has not confirmed. None: unknown.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn unconfirmed(socket: &tokio::net::TcpStream) -> Option<u32> {
    use std::{ffi::c_int, os::fd::AsRawFd};
    unsafe extern "C" {
        fn ioctl(fd: c_int, request: std::ffi::c_ulong, ...) -> c_int;
    }
    const SIOCOUTQ: std::ffi::c_ulong = 0x5411;
    let mut bytes: c_int = 0;
    // SAFETY: the socket is open and SIOCOUTQ writes one int.
    let result = unsafe { ioctl(socket.as_raw_fd(), SIOCOUTQ, &raw mut bytes) };
    (result == 0).then(|| u32::try_from(bytes).ok()).flatten()
}

#[cfg(windows)]
fn unconfirmed(socket: &tokio::net::TcpStream) -> Option<u32> {
    use std::{ffi::c_void, os::windows::io::AsRawSocket, ptr::null_mut};
    #[link(name = "ws2_32")]
    unsafe extern "system" {
        fn WSAIoctl(
            socket: usize,
            code: u32,
            input: *const c_void,
            input_size: u32,
            output: *mut c_void,
            output_size: u32,
            returned: *mut u32,
            overlapped: *mut c_void,
            completion: *mut c_void,
        ) -> i32;
    }
    const SIO_TCP_INFO: u32 = 0xd800_0027;
    // TCP_INFO_v0 is 88 bytes, BytesInFlight the eighth number in it.
    let (version, mut info, mut returned) = (0u32, [0u64; 11], 0u32);
    // SAFETY: the socket is open, the sizes are those of the values.
    let result = unsafe {
        WSAIoctl(
            socket.as_raw_socket() as usize,
            SIO_TCP_INFO,
            (&raw const version).cast(),
            4,
            (&raw mut info).cast(),
            88,
            &mut returned,
            null_mut(),
            null_mut(),
        )
    };
    (result == 0 && returned >= 32).then(|| (info[3] >> 32) as u32)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "android")))]
fn unconfirmed(_: &tokio::net::TcpStream) -> Option<u32> {
    None
}

/// TCP's round trip in milliseconds, for the phone's line figures.
#[cfg(any(target_os = "linux", target_os = "android"))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn round_trip(socket: &tokio::net::TcpStream) -> Option<u32> {
    use std::{ffi::c_int, os::fd::AsRawFd};
    unsafe extern "C" {
        fn getsockopt(
            fd: c_int,
            level: c_int,
            name: c_int,
            value: *mut u32,
            len: *mut u32,
        ) -> c_int;
    }
    // struct tcp_info: eight bytes, then numbers; tcpi_rtt, in microseconds, is
    // the sixteenth of them. IPPROTO_TCP and TCP_INFO.
    let (mut info, mut len) = ([0u32; 18], 72u32);
    // SAFETY: the socket is open, `info` has `len` bytes.
    let result = unsafe { getsockopt(socket.as_raw_fd(), 6, 11, info.as_mut_ptr(), &mut len) };
    (result == 0 && len >= 72 && info[17] > 0).then(|| info[17].div_ceil(1000))
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
#[allow(dead_code)]
pub fn round_trip(_: &tokio::net::TcpStream) -> Option<u32> {
    None
}

pub fn clear(socket: &tokio::net::TcpStream) -> bool {
    unconfirmed(socket) == Some(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs for `ms` in steps of 12 ms. Answers come `answer` ms after a
    /// question. Returns when it was given up, and the number of questions.
    fn run(
        ms: u64,
        keys: bool,
        tcp: bool,
        answer: impl Fn(u64) -> Option<u64>,
    ) -> (Option<u64>, u32) {
        let start = Instant::now();
        let mut silence = Silence::new(start);
        let (mut due, mut asks) = (Vec::new(), 0);
        for at in (0..ms).step_by(12) {
            let now = start + Duration::from_millis(at);
            if due.iter().any(|&when| when <= at) {
                due.retain(|&when| when > at);
                silence.heard(now);
            }
            if keys {
                silence.input();
            }
            match silence.next(now, || tcp) {
                Act::Ask => {
                    asks += 1;
                    due.extend(answer(at).map(|wait| at + wait));
                }
                Act::Lost => return (Some(at), asks),
                Act::Nothing => {}
            }
        }
        (None, asks)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tcp_tells_its_round_trip() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut near = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let mut far = listener.accept().unwrap().0;
        near.write_all(b"x").unwrap();
        far.read_exact(&mut [0]).unwrap();
        near.set_nonblocking(true).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .build()
            .unwrap();
        let _in = rt.enter();
        let near = tokio::net::TcpStream::from_std(near).unwrap();
        // Loopback: well under a tenth of a second, and never nothing.
        assert!((1..100).contains(&round_trip(&near).unwrap()));
    }

    #[test]
    fn silence_is_noticed_within_three_seconds_of_use() {
        let (lost, _) = run(60_000, true, true, |at| (at < 30_000).then_some(60));
        let lost = lost.unwrap() - 30_000;
        assert!((1500..3000).contains(&lost), "{lost}");
    }

    #[test]
    fn nobody_is_there_and_it_is_still_noticed() {
        let (lost, asks) = run(60_000, false, true, |at| (at < 30_000).then_some(60));
        assert!(lost.unwrap() - 30_000 < 7000);
        assert!(asks < 12);
    }

    #[test]
    fn noticed_also_after_answers_that_came_late() {
        let start = Instant::now();
        let mut silence = Silence::new(start);
        let after = |ms| start + Duration::from_millis(ms);
        assert_eq!(silence.next(after(5000), || true), Act::Ask);
        silence.heard(after(5060));
        assert_eq!(silence.next(after(10_060), || true), Act::Ask);
        silence.heard(after(16_060));
        for at in [21_060, 21_560, 22_060] {
            assert_eq!(silence.next(after(at), || true), Act::Ask);
        }
        assert_eq!(silence.next(after(25_000), || true), Act::Nothing);
        assert_eq!(silence.next(after(25_600), || true), Act::Lost);
    }

    #[test]
    fn no_false_alarm() {
        // A still desktop, a long line, one that loses two answers of three.
        assert_eq!(run(600_000, false, true, |_| Some(60)).0, None);
        assert_eq!(run(600_000, true, true, |_| Some(900)).0, None);
        let lossy = |at: u64| ((at / 500).is_multiple_of(3)).then_some(200);
        assert_eq!(run(600_000, true, true, lossy).0, None);
        // The whole line is gone: TCP decides.
        assert_eq!(
            run(60_000, true, false, |at| (at < 9000).then_some(60)).0,
            None
        );
        // A computer that never answers such a question.
        assert_eq!(run(60_000, true, true, |_| None).0, None);
    }

    #[tokio::test]
    async fn the_system_tells_what_is_unconfirmed() {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut near = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let _far = listener.accept().await.unwrap();
        near.write_all(&[1; 100]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        // Wine does not know the question.
        assert!(matches!(unconfirmed(&near), Some(0) | None));
        #[cfg(target_os = "linux")]
        {
            // Nobody reads: the buffers fill up and the rest stays here.
            let much = vec![1; 40_000_000];
            let full = near.write_all(&much);
            assert!(
                tokio::time::timeout(Duration::from_millis(500), full)
                    .await
                    .is_err()
            );
            assert!(unconfirmed(&near).unwrap() > 0);
        }
    }
}
