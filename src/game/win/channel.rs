//! Our channel to the viewer, opened by a program inside the remote session. The
//! order of calls is that of Microsoft's example, see DESIGN-GAME.md.
use crate::game::{
    link::NAME,
    pipe::ROOM,
    stay::Ends,
    trace::{Step, count},
};
use anyhow::{Context as _, Result, bail};
use std::{
    ffi::CString,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    sync::Arc,
    thread,
};
use tokio::sync::mpsc::{Receiver, Sender, channel};
use windows::{
    Win32::{
        Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_IO_PENDING, HANDLE},
        Storage::FileSystem::{ReadFile, WriteFile},
        System::{
            IO::{GetOverlappedResult, OVERLAPPED},
            RemoteDesktop::*,
            Threading::{CreateEventW, GetCurrentProcess},
        },
    },
    core::{Owned, PCSTR},
};

/// In front of everything that is read: length and flags.
const HEAD: usize = 8;
const LAST: u8 = 2;
/// Windows cuts longer messages from the viewer into parts of this size.
const PART: usize = 1600;

struct Channel(OwnedHandle);

/// Fails at once if the viewer does not know the channel, or nobody is there.
pub fn open() -> Result<Ends> {
    let ours = Arc::new(Channel::open()?);
    let (sink, come) = channel(ROOM);
    let (go, out) = channel(ROOM);
    let other = ours.clone();
    // Both end with the channel.
    thread::spawn(move || ours.listen(&sink));
    thread::spawn(move || other.speak(out));
    Ok(Ends { come, go })
}

impl Channel {
    fn open() -> Result<Self> {
        let name = CString::new(NAME)?;
        // First in line, and not packed: video cannot be packed any further.
        let how = WTS_CHANNEL_OPTION_DYNAMIC
            | WTS_CHANNEL_OPTION_DYNAMIC_PRI_REAL
            | WTS_CHANNEL_OPTION_DYNAMIC_NO_COMPRESS;
        unsafe {
            let name = PCSTR(name.as_ptr().cast());
            let channel = WTSVirtualChannelOpenEx(WTS_CURRENT_SESSION, name, how)?;
            let (mut file, mut length) = (std::ptr::null_mut(), 0);
            let asked =
                WTSVirtualChannelQuery(channel, WTSVirtualFileHandle, &mut file, &mut length);
            let mut ours = HANDLE::default();
            let taken = asked.context("No file for the channel").and_then(|()| {
                let theirs = file.cast::<HANDLE>().read_unaligned();
                WTSFreeMemory(file);
                let me = GetCurrentProcess();
                DuplicateHandle(me, theirs, me, &mut ours, 0, false, DUPLICATE_SAME_ACCESS)?;
                Ok(())
            });
            let _ = WTSVirtualChannelClose(channel);
            taken?;
            Ok(Self(OwnedHandle::from_raw_handle(ours.0)))
        }
    }

    /// Waits for `start` to be done. Returns how many bytes it moved.
    fn wait(
        &self,
        start: impl FnOnce(HANDLE, *mut OVERLAPPED) -> windows::core::Result<()>,
    ) -> Result<usize> {
        let file = HANDLE(self.0.as_raw_handle());
        unsafe {
            let event = Owned::new(CreateEventW(None, true, false, None)?);
            let mut state = OVERLAPPED {
                hEvent: *event,
                ..Default::default()
            };
            match start(file, &mut state) {
                Err(e) if e.code() != ERROR_IO_PENDING.to_hresult() => return Err(e.into()),
                _ => {}
            }
            let mut length = 0;
            GetOverlappedResult(file, &state, &mut length, true)?;
            Ok(length as usize)
        }
    }

    fn listen(&self, sink: &Sender<Vec<u8>>) -> Result<()> {
        let mut part = [0; HEAD + PART];
        let mut message = Vec::new();
        loop {
            let length = self.wait(|file, state| unsafe {
                ReadFile(file, Some(&mut part), None, Some(state))
            })?;
            let Some((head, data)) = part[..length].split_at_checked(HEAD) else {
                bail!("A part without a head");
            };
            message.extend_from_slice(data);
            if head[4] & LAST != 0 {
                sink.blocking_send(std::mem::take(&mut message))?;
            } else if message.len() > 4 * PART {
                bail!("Too long");
            }
        }
    }

    fn speak(&self, mut out: Receiver<Vec<u8>>) -> Result<()> {
        while let Some(message) = out.blocking_recv() {
            self.wait(|file, state| unsafe { WriteFile(file, Some(&message), None, Some(state)) })?;
            count(Step::Written);
        }
        Ok(())
    }
}
