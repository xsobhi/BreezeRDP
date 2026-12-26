//! Gamepads that games see as Xbox 360 controllers. Needs the ViGEmBus driver,
//! which we neither bring nor install.
use crate::game::{
    line::Line,
    word::{Hint, Pad, Word},
};
use std::sync::{
    Arc,
    mpsc::{Sender, channel},
};
use vigem_client::{Client, Error, TargetId, XButtons, XGamepad, Xbox360Wired};

type Target = Xbox360Wired<Arc<Client>>;

fn plug(client: &Arc<Client>, line: &Arc<Line>, which: u8) -> Result<Target, Error> {
    let mut target = Xbox360Wired::new(client.clone(), TargetId::XBOX360_WIRED);
    target.plugin()?;
    target.wait_ready()?;
    let line = line.clone();
    // Its thread ends when the gamepad is unplugged.
    target.request_notification()?.spawn_thread(move |_, now| {
        line.say([Word::Rumble {
            which,
            heavy: now.large_motor,
            light: now.small_motor,
        }]);
    });
    Ok(target)
}

/// Plugging one in takes a moment, so this has a thread of its own. Ends, and
/// unplugs all, when the sender is dropped.
pub fn start(line: Arc<Line>) -> Sender<(u8, Option<Pad>)> {
    let (say, hear) = channel::<(u8, Option<Pad>)>();
    std::thread::spawn(move || {
        let run = || -> Result<(), Error> {
            let client = Arc::new(Client::connect()?);
            let mut targets: [Option<Target>; 4] = Default::default();
            while let Ok((which, state)) = hear.recv() {
                let slot = &mut targets[usize::from(which)];
                let Some(pad) = state else {
                    *slot = None;
                    continue;
                };
                let target = match slot {
                    Some(target) => target,
                    None => slot.insert(plug(&client, &line, which)?),
                };
                let [thumb_lx, thumb_ly, thumb_rx, thumb_ry] = pad.sticks;
                target.update(&XGamepad {
                    buttons: XButtons(pad.buttons),
                    left_trigger: pad.triggers[0],
                    right_trigger: pad.triggers[1],
                    thumb_lx,
                    thumb_ly,
                    thumb_rx,
                    thumb_ry,
                })?;
            }
            Ok(())
        };
        if let Err(e) = run() {
            eprintln!(
                "Game mode: gamepads need the ViGEmBus driver on this computer: {e}. \
                 It is free: https://github.com/nefarius/ViGEmBus/releases"
            );
            line.say([Word::Hint(Hint::NoPadDriver)]);
        }
    });
    say
}
