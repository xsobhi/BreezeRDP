//! The host's end of the channel for tickets, and the port that they open.
use super::{
    camera::{AGAIN, Again, BROKEN, Camera, Film},
    link::{LATER, LONGEST, NAME, NO, Raw, STATE, VERSION},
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
use std::{
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::Relaxed},
    },
};
use tokio::{runtime::Handle, task::AbortHandle};

/// The host's end, for as many RDP connections as come.
#[derive(Clone)]
pub struct Gate {
    pub door: Arc<dyn Fn() -> Result<Door> + Send + Sync>,
    /// The signed-in session goes on as before while game mode shows the screen.
    pub beside: bool,
    pub camera: Camera,
}

impl Gate {
    /// For a host at the address `at`. Game mode takes the port after it if that
    /// is free, so that a firewall can be opened for it.
    pub fn after(
        at: SocketAddr,
        cert: CertificateDer<'static>,
        key: Arc<PrivatePkcs8KeyDer<'static>>,
        camera: Camera,
    ) -> Self {
        let open = move |port| {
            let at = SocketAddr::new(at.ip(), port);
            Door::open(at, cert.clone(), key.clone_key().into())
        };
        let next = at.port().checked_add(1);
        let door = move || next.map_or_else(|| open(0), |port| open(port).or_else(|_| open(0)));
        Self {
            door: Arc::new(door),
            beside: false,
            camera,
        }
    }
}

impl DynamicChannelFactory for Gate {
    fn attach(&self, channels: DrdynvcServer) -> DrdynvcServer {
        channels.with_dynamic_channel(Keeper::new(self.clone()))
    }
}

/// Belongs to one RDP connection. The port closes and game mode ends with it.
pub struct Keeper {
    gate: Gate,
    open: Option<(Arc<Door>, AbortHandle)>,
    formats: Arc<AtomicU8>,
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
        Ok(vec![Box::new(Raw(self.answer(message)))])
    }
    fn close(&mut self, _: u32) {
        self.shut();
    }
}

impl Keeper {
    pub fn new(gate: Gate) -> Self {
        Self {
            gate,
            open: None,
            formats: Arc::default(),
        }
    }

    /// The desktop goes on, whatever becomes of this.
    pub fn answer(&mut self, question: &[u8]) -> Vec<u8> {
        let now = (self.gate.camera.now)();
        match question {
            [STATE, ..] => vec![STATE, (now.open && now.full).into()],
            [VERSION, ..] if !now.open => vec![LATER],
            _ => self.ticket(question).unwrap_or_else(|e| {
                eprintln!("Game mode did not start: {e:#}");
                [&[NO], short(&e).as_bytes()].concat()
            }),
        }
    }

    fn ticket(&mut self, question: &[u8]) -> Result<Vec<u8>> {
        let [VERSION, formats, ..] = question else {
            bail!("the viewer has another version");
        };
        self.formats.store(*formats, Relaxed);
        let door = match &self.open {
            Some((door, _)) => door,
            None => {
                let door = Arc::new((self.gate.door)()?);
                let guests = guests(
                    door.clone(),
                    self.gate.camera.film.clone(),
                    self.formats.clone(),
                );
                let guests = tokio::spawn(guests);
                &self.open.insert((door, guests.abort_handle())).0
            }
        };
        let mut ticket = door.ticket()?;
        ticket.beside = self.gate.beside;
        Ok(ticket.write())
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

fn short(e: &anyhow::Error) -> String {
    format!("{e:#}").chars().take(200).collect()
}

/// Ends game mode for the viewer when dropped.
struct Guest(Connection);
impl Drop for Guest {
    fn drop(&mut self) {
        self.0.close(VarInt::from_u32(0), b"");
    }
}

async fn guests(door: Arc<Door>, film: Film, formats: Arc<AtomicU8>) {
    let mut _present;
    let runtime = Handle::current();
    while let Ok(connection) = door.visitor().await {
        let (film, runtime) = (film.clone(), runtime.clone());
        let formats = formats.load(Relaxed);
        // A viewer that comes again takes the place of its lost connection.
        _present = Guest(connection.clone());
        std::thread::spawn(move || {
            let _inside = runtime.enter();
            if let Err(e) = film(connection.clone(), formats) {
                eprintln!("Game mode ended: {e:#}");
                let how = if e.is::<Again>() { AGAIN } else { BROKEN };
                connection.close(VarInt::from_u32(how), short(&e).as_bytes());
            }
        });
    }
}
