//! Game mode inside an ordinary Windows session: Windows signs the person in and
//! keeps doing what it does. A small helper in that session opens our channel to
//! the viewer, and everything of game mode goes through it: no other port, no
//! second password, and nobody else can reach it.
use super::{
    camera::Camera,
    gate::{Gate, Keeper},
    link::PACKET,
    pipe::Pipe,
    quic::Door,
};
use crate::auth::Identity;
use std::sync::Arc;
use tokio::sync::mpsc::{Receiver, Sender};

/// Messages of an open channel. Both close with it.
pub struct Ends {
    pub come: Receiver<Vec<u8>>,
    pub go: Sender<Vec<u8>>,
}

/// Until the viewer leaves.
pub async fn serve(mut ends: Ends, identity: &Identity, camera: Camera) {
    let (pipe, packets) = Pipe::new(ends.go.clone());
    let (cert, key) = (identity.cert.clone(), identity.private.clone());
    let mut keeper = Keeper::new(Gate {
        door: Arc::new(move || Door::over(pipe.clone(), cert.clone(), key.clone_key().into())),
        beside: true,
        camera,
    });
    while let Some(message) = ends.come.recv().await {
        if message.first() == Some(&PACKET) {
            let _ = packets.try_send(message);
        } else if ends.go.send(keeper.answer(&message)).await.is_err() {
            break;
        }
    }
}
