//! This computer's gamepads, up to four: everything that Windows knows as an Xbox
//! controller. Looks every 2 ms, but only while the viewer has the focus.
// shortcut: PlayStation and other gamepads work only through a program that shows
// them as Xbox controllers, like Steam. Read them with Windows.Gaming.Input when
// somebody has one.
use super::pane::Pane;
use crate::game::{
    line::Line,
    word::{self, Word},
};
use std::{
    sync::{Arc, atomic::Ordering::Relaxed},
    time::Duration,
};
use windows::{
    Win32::{
        System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
        UI::Input::XboxController::{XINPUT_STATE, XINPUT_VIBRATION},
    },
    core::{PCSTR, s, w},
};

type Look = unsafe extern "system" fn(u32, *mut XINPUT_STATE) -> u32;
type Shake = unsafe extern "system" fn(u32, *const XINPUT_VIBRATION) -> u32;

/// Loaded here, because a Windows Server may not have it.
fn functions() -> Option<(Look, Shake)> {
    unsafe {
        let file = w!("xinput1_4.dll");
        let library = LoadLibraryExW(file, None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        // Number 100 is XInputGetState with the Xbox button, which that leaves out.
        let look = GetProcAddress(library, PCSTR(100 as *const u8))
            .or_else(|| GetProcAddress(library, s!("XInputGetState")))?;
        let shake = GetProcAddress(library, s!("XInputSetState"))?;
        Some((
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Look>(look),
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Shake>(shake),
        ))
    }
}

fn read(look: Look, which: u8) -> Option<word::Pad> {
    let mut state = XINPUT_STATE::default();
    let there = unsafe { look(which.into(), &mut state) } == 0;
    let pad = state.Gamepad;
    there.then_some(word::Pad {
        buttons: pad.wButtons.0,
        triggers: [pad.bLeftTrigger, pad.bRightTrigger],
        sticks: [pad.sThumbLX, pad.sThumbLY, pad.sThumbRX, pad.sThumbRY],
    })
}

/// Until the line ends.
pub fn start(line: Arc<Line>, pane: Arc<Pane>) {
    std::thread::spawn(move || {
        let Some((look, shake)) = functions() else {
            return;
        };
        let rumble = |which: u8, now: u16| {
            // Both are 0 to 255 on the line, and 257 times that here.
            let [heavy, light] = now.to_le_bytes().map(|v| u16::from(v) * 257);
            let how = XINPUT_VIBRATION {
                wLeftMotorSpeed: heavy,
                wRightMotorSpeed: light,
            };
            unsafe { shake(which.into(), &how) };
        };
        let (mut before, mut shaken) = ([None; 4], [0; 4]);
        let mut turn = 0u32;
        while !line.over() {
            let active = pane.active.load(Relaxed);
            for which in 0..4u8 {
                let at = usize::from(which);
                // Asking for one that is not there takes long: each every 2 s.
                if before[at].is_none() && turn % 1000 != u32::from(which) * 250 {
                    continue;
                }
                let now =
                    read(look, which).map(|pad| if active { pad } else { word::Pad::default() });
                if now != before[at] {
                    before[at] = now;
                    line.say([Word::Pad { which, state: now }]);
                }
                let wanted = if active {
                    pane.rumble[at].load(Relaxed)
                } else {
                    0
                };
                if shaken[at] != wanted {
                    shaken[at] = wanted;
                    rumble(which, wanted);
                }
            }
            turn = turn.wrapping_add(1);
            std::thread::sleep(Duration::from_millis(2));
        }
        for which in (0..4).filter(|w| shaken[usize::from(*w)] != 0) {
            rumble(which, 0);
        }
    });
}
