//! The helper in a remote session of Windows: `breezerdp session`.
use super::{channel, film::camera, now::now};
use crate::{
    auth,
    game::{Camera, camera::Now, stay::serve, trace},
};
use anyhow::{Result, ensure};
use std::time::Duration;
use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError},
        System::{RemoteDesktop::*, Threading::CreateMutexW},
    },
    core::{Owned, PWSTR, w},
};

/// How often to look for a new connection.
const LOOK: Duration = Duration::from_secs(2);
/// The viewer may need a moment before it takes channels. One that does not know
/// ours is left alone after that.
const TRIES: u32 = 10;

/// Until the person signs out.
pub async fn session() -> Result<()> {
    // Gone with this process.
    let _only = unsafe { Owned::new(CreateMutexW(None, true, w!("Local\\BreezeRDP session"))?) };
    ensure!(
        unsafe { GetLastError() } != ERROR_ALREADY_EXISTS,
        "The helper already runs in this session"
    );
    trace::start();
    let identity = auth::identity()?;
    let camera = Camera {
        // The whole desktop is to come from the graphics card, not only games.
        now: || Now {
            full: true,
            ..now()
        },
        ..camera(None, true)
    };
    let (mut seen, mut tries) = (None, 0);
    loop {
        let this = connected();
        if this != seen {
            (seen, tries) = (this, 0);
        }
        if seen.is_some() && tries < TRIES {
            tries += 1;
            if let Ok(ends) = channel::open() {
                trace::say("The channel is open");
                serve(ends, &identity, camera.clone()).await;
                trace::say("The channel is closed");
                // The next one may come at once, or this one again.
                tries = 0;
            }
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// When the present viewer connected. None: nobody is there.
fn connected() -> Option<i64> {
    unsafe {
        let (mut text, mut length) = (PWSTR::null(), 0);
        WTSQuerySessionInformationW(
            Some(WTS_CURRENT_SERVER_HANDLE),
            WTS_CURRENT_SESSION,
            WTSSessionInfo,
            &mut text,
            &mut length,
        )
        .ok()?;
        let info = text.0.cast::<WTSINFOW>().read_unaligned();
        WTSFreeMemory(text.0.cast());
        (info.State == WTSActive).then_some(info.ConnectTime)
    }
}
