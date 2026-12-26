//! The host's end of the channel for tickets, and the port that they open.
use super::{
    link::{H264, LONGEST, NAME, NO, Raw, VERSION},
    quic::Door,
};
use anyhow::{Result, bail};
use ironrdp_core::impl_as_any;
use ironrdp_dvc::{DrdynvcServer, DvcMessage, DvcProcessor, DvcServerProcessor};
use ironrdp_pdu::PduResult;
use ironrdp_server::DynamicChannelFactory;
use quinn::{
    Connection, VarInt,
    rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer},
};
use std::{net::SocketAddr, sync::Arc};
use tokio::{runtime::Handle, task::AbortHandle};

/// Films the screen for one viewer until the connection ends. Has a thread of its
/// own, from which it can start tasks.
pub type Camera = Arc<dyn Fn(Connection) -> Result<()> + Send + Sync>;

/// The host's end, for as many RDP connections as come.
#[derive(Clone)]
pub struct Gate {
    /// Address of the RDP connection. Game mode takes the port after it if that
    /// is free, so that a firewall can be opened for it.
    pub at: SocketAddr,
    pub cert: CertificateDer<'static>,
    pub key: Arc<PrivatePkcs8KeyDer<'static>>,
    pub camera: Camera,
}

impl DynamicChannelFactory for Gate {
    fn attach(&self, channels: DrdynvcServer) -> DrdynvcServer {
        channels.with_dynamic_channel(Keeper {
            gate: self.clone(),
            open: None,
        })
    }
}

/// Belongs to one RDP connection. The port closes and game mode ends with it.
struct Keeper {
    gate: Gate,
    open: Option<(Arc<Door>, AbortHandle)>,
}

impl_as_any!(Keeper);
impl DvcServerProcessor for Keeper {}
impl DvcProcessor for Keeper {
    fn channel_name(&self) -> &str {
        NAME
    }
    fn max_message_size(&self) -> Option<usize> {
        Some(LONGEST)
    }
    fn start(&mut self, _: u32) -> PduResult<Vec<DvcMessage>> {
        Ok(Vec::new())
    }
    fn process(&mut self, _: u32, message: &[u8]) -> PduResult<Vec<DvcMessage>> {
        // The desktop goes on, whatever becomes of this.
        let answer = self.answer(message).unwrap_or_else(|e| {
            eprintln!("Game mode did not start: {e:#}");
            vec![NO]
        });
        Ok(vec![Box::new(Raw(answer))])
    }
    fn close(&mut self, _: u32) {
        self.shut();
    }
}

impl Keeper {
    fn answer(&mut self, question: &[u8]) -> Result<Vec<u8>> {
        let [VERSION, formats, ..] = question else {
            bail!("the viewer has another version");
        };
        if formats & H264 == 0 {
            bail!("the viewer has no H.264");
        }
        let door = match &self.open {
            Some((door, _)) => door,
            None => &self.open.insert(self.door()?).0,
        };
        Ok(door.ticket()?.write())
    }

    fn door(&self) -> Result<(Arc<Door>, AbortHandle)> {
        let Gate { at, cert, key, .. } = &self.gate;
        let open = |port| {
            let at = SocketAddr::new(at.ip(), port);
            Door::open(at, cert.clone(), key.clone_key().into())
        };
        let next = at.port().checked_add(1);
        let door = next.map_or_else(|| open(0), |port| open(port).or_else(|_| open(0)));
        let door = Arc::new(door?);
        let guests = tokio::spawn(guests(door.clone(), self.gate.camera.clone()));
        Ok((door, guests.abort_handle()))
    }

    fn shut(&mut self) {
        if let Some((_, guests)) = self.open.take() {
            guests.abort();
        }
    }
}

impl Drop for Keeper {
    fn drop(&mut self) {
        self.shut();
    }
}

/// Ends game mode for the viewer when dropped.
struct Guest(Connection);
impl Drop for Guest {
    fn drop(&mut self) {
        self.0.close(VarInt::from_u32(0), b"");
    }
}

async fn guests(door: Arc<Door>, camera: Camera) {
    let mut _present;
    let runtime = Handle::current();
    while let Ok(connection) = door.visitor().await {
        let (camera, runtime) = (camera.clone(), runtime.clone());
        // A viewer that comes again takes the place of its lost connection.
        _present = Guest(connection.clone());
        std::thread::spawn(move || {
            let _inside = runtime.enter();
            if let Err(e) = camera(connection.clone()) {
                eprintln!("Game mode ended: {e:#}");
                let reason: String = format!("{e:#}").chars().take(200).collect();
                connection.close(VarInt::from_u32(1), reason.as_bytes());
            }
        });
    }
}
