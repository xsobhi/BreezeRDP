//! The connection on a task of its own, so that neither a slow drawing nor a
//! window that is being dragged holds up the network, the sound or the input.
#[cfg(windows)]
use crate::game::{Visit, Wish};
use crate::{
    client::Session,
    game::trace::{Step, count},
    monitors::Want,
    scene::Shared,
};
use anyhow::Result;
use ironrdp_input::Operation;
use ironrdp_session::ActiveStageOutput;
use std::{
    sync::{Arc, atomic::Ordering::Relaxed},
    time::{Duration, Instant},
};
use tokio::{
    sync::mpsc::UnboundedReceiver,
    time::{MissedTickBehavior, interval, timeout},
};

/// From the window to the connection.
pub enum Order {
    Input(Vec<Operation>),
    /// Let go of all keys and buttons.
    Release,
    /// Scroll Lock, Num Lock and Caps Lock, as they are here.
    #[cfg(windows)]
    Locks(bool, bool, bool),
    Resize(Want),
    /// The window got or lost the focus.
    Focus(bool),
    /// Game mode in this part of the window, or none, and whether the person chose it.
    #[cfg(windows)]
    Game(Option<Arc<crate::game::Pane>>, bool),
    /// No more of the files that are under way.
    #[cfg_attr(not(windows), allow(dead_code))]
    StopFiles,
}

/// Game mode exists on Windows only.
#[cfg(not(windows))]
#[derive(Default)]
struct Visit;
#[cfg(not(windows))]
impl Visit {
    async fn packet(&mut self) -> Vec<u8> {
        std::future::pending().await
    }
}

/// What piled up while the line was busy: of several positions of the pointer in a
/// row only the last one matters.
fn thin(list: &mut Vec<Operation>) {
    let moves = |o: Option<&Operation>| matches!(o, Some(Operation::MouseMove(_)));
    let mut kept: Vec<Operation> = Vec::with_capacity(list.len());
    for operation in list.drain(..) {
        if moves(Some(&operation)) && moves(kept.last()) {
            kept.pop();
        }
        kept.push(operation);
    }
    *list = kept;
}

/// Runs until the window is closed or the connection ends. The second value
/// tells whether the desktop came over UDP at the end.
pub async fn run(
    mut session: Session,
    shared: Arc<Shared>,
    orders: UnboundedReceiver<Order>,
) -> (Result<()>, bool) {
    let result = pass(&mut session, &shared, orders).await;
    shared.ring();
    let over_udp = session.over_udp();
    session.keep_pictures();
    (result, over_udp)
}

async fn clipboard(session: &mut Session, shared: &Shared) -> Result<()> {
    if let Some(notice) = session.clipboard().await? {
        shared.frame().notice = Some(notice);
        shared.ring();
    }
    Ok(())
}

/// For a test: this connection is gone (0), or nothing is taken from it for so many
/// seconds, as when the line stands still.
#[cfg(test)]
pub static CUT: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);

async fn pass(
    session: &mut Session,
    shared: &Shared,
    mut orders: UnboundedReceiver<Order>,
) -> Result<()> {
    let mut tick = interval(Duration::from_millis(12));
    tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
    let mut size: Option<(Want, Instant)> = None;
    let mut next = None;
    let mut game = Visit::default();
    loop {
        let order = match next.take() {
            Some(order) => Some(order),
            None => tokio::select! {
                // A person's input goes before pictures.
                biased;
                order = orders.recv() => {
                    let Some(order) = order else { break };
                    Some(order)
                }
                _ = tick.tick() => {
                    #[cfg(test)]
                    let cut = CUT.lock().unwrap().take();
                    #[cfg(test)]
                    match cut {
                        Some(0) => {
                            let gone = std::io::ErrorKind::ConnectionReset;
                            return Err(std::io::Error::from(gone).into());
                        }
                        Some(long) => tokio::time::sleep(Duration::from_secs(long)).await,
                        None => {}
                    }
                    session.watch().await?;
                    clipboard(session, shared).await?;
                    shared.monitors.store(session.monitors(), Relaxed);
                    // The server may not be ready for a new size yet.
                    if let Some((want, since)) = &size
                        && (since.elapsed() > Duration::from_secs(5)
                            || session.resize(want).await?)
                    {
                        size = None;
                    }
                    None
                }
                packet = game.packet() => {
                    session.say_game(packet).await?;
                    None
                }
                outputs = session.read() => {
                    let outputs = outputs?;
                    let mut areas = Vec::new();
                    let mut anew = false;
                    for output in &outputs {
                        match output {
                            ActiveStageOutput::GraphicsUpdate(area) => areas.push(area.clone()),
                            ActiveStageOutput::DeactivateAll => anew = true,
                            _ => {}
                        }
                    }
                    if !areas.is_empty() {
                        count(Step::Desktop);
                        shared.update(&session.image, &areas);
                    }
                    session.outputs(outputs).await?;
                    if anew {
                        shared.update(&session.image, &[]);
                    }
                    // The next part of a file is not to wait for the clock.
                    clipboard(session, shared).await?;
                    None
                }
            },
        };
        #[cfg(windows)]
        if let Some(wish) = game.step(session).await? {
            match wish {
                Wish::Tell(notice) => shared.frame().notice = Some(notice),
                Wish::Switch(on) => *shared.game.lock().unwrap() = Some(on),
            }
            shared.ring();
        }
        match order {
            Some(Order::Input(mut list)) => {
                while next.is_none() {
                    match orders.try_recv() {
                        Ok(Order::Input(more)) => list.extend(more),
                        Ok(other) => next = Some(other),
                        Err(_) => break,
                    }
                }
                thin(&mut list);
                session.send(Some(list)).await?;
            }
            Some(Order::Release) => session.send(None).await?,
            #[cfg(windows)]
            Some(Order::Locks(scroll, num, caps)) => session.locks(scroll, num, caps).await?,
            #[cfg(windows)]
            Some(Order::Game(pane, chosen)) => game.order(session, pane, chosen).await?,
            Some(Order::Focus(focused)) => session.focus(focused),
            Some(Order::StopFiles) => session.stop_files(),
            Some(Order::Resize(want)) => size = Some((want, Instant::now())),
            None => {}
        }
    }
    let _ = timeout(Duration::from_secs(2), session.close()).await;
    Ok(())
}

#[test]
fn only_the_last_position_in_a_row_is_sent() {
    use ironrdp_input::{MouseButton, MousePosition};
    let at = |x| Operation::MouseMove(MousePosition { x, y: 0 });
    let press = || Operation::MouseButtonPressed(MouseButton::Left);
    let mut list = vec![at(1), at(2), press(), at(3), at(4), at(5)];
    thin(&mut list);
    assert_eq!(
        format!("{list:?}"),
        format!("{:?}", [at(2), press(), at(5)])
    );
}
