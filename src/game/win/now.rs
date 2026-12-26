//! What this session's screen shows at this moment.
use crate::game::camera::Now;
use windows::Win32::{
    System::StationsAndDesktops::{
        CloseDesktop, DESKTOP_CONTROL_FLAGS, DESKTOP_READOBJECTS, OpenInputDesktop,
    },
    UI::Shell::{
        QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN,
        SHQueryUserNotificationState,
    },
};

pub fn now() -> Now {
    Now {
        open: open(),
        // What Windows itself asks before it shows a notification.
        full: unsafe { SHQueryUserNotificationState() }.is_ok_and(|state| {
            [
                QUNS_BUSY,
                QUNS_RUNNING_D3D_FULL_SCREEN,
                QUNS_PRESENTATION_MODE,
            ]
            .contains(&state)
        }),
    }
}

/// Ordinary programs may not even look at the desktop of the lock screen and of
/// permission prompts.
fn open() -> bool {
    unsafe {
        let desktop = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS);
        desktop.map(|d| CloseDesktop(d)).is_ok()
    }
}
