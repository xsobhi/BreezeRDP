//! Who gets in, with real sockets.
use crate::game::{
    quic::{Door, enter},
    ticket::Ticket,
};
use quinn::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::time::timeout;

pub const HERE: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

pub fn door() -> Arc<Door> {
    let pair = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
    let key = PrivatePkcs8KeyDer::from(pair.signing_key.serialize_der());
    let cert: CertificateDer = pair.cert.der().clone();
    Arc::new(Door::open((HERE, 0).into(), cert, key.into()).unwrap())
}

/// Passes packets on to `to` and counts the answers. Returns its own port.
fn listener(to: u16) -> (u16, Arc<AtomicUsize>) {
    let answers = Arc::new(AtomicUsize::new(0));
    let socket = UdpSocket::bind((HERE, 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    let count = answers.clone();
    std::thread::spawn(move || {
        let (mut viewer, mut buf) = (None, [0; 2048]);
        while let Ok((length, from)) = socket.recv_from(&mut buf) {
            let to = if from.port() == to {
                count.fetch_add(1, Ordering::Relaxed);
                viewer.unwrap()
            } else {
                viewer = Some(from);
                SocketAddr::new(HERE, to)
            };
            socket.send_to(&buf[..length], to).unwrap();
        }
    });
    (port, answers)
}

async fn answers(door: &Arc<Door>, change: impl FnOnce(&mut Ticket)) -> (bool, usize) {
    let mut ticket = door.ticket().unwrap();
    let (port, answers) = listener(ticket.port);
    ticket.port = port;
    change(&mut ticket);
    let entered = timeout(Duration::from_secs(2), enter(HERE, &ticket)).await;
    let open = matches!(entered, Ok(Ok(_)));
    (open, answers.load(Ordering::Relaxed))
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_ticket_gets_an_answer() {
    let door = door();
    let waiting = door.clone();
    let visitors = tokio::spawn(async move {
        let mut inside = Vec::new();
        while let Ok(connection) = waiting.visitor().await {
            inside.push(connection);
        }
    });
    let (open, count) = answers(&door, |_| ()).await;
    assert!(open && count > 0);
    // Without the knock: a proper QUIC greeting, and not one byte comes back.
    assert_eq!(answers(&door, |t| t.knock = [9; 16]).await, (false, 0));
    // The right knock but another secret, or not our certificate.
    assert!(!answers(&door, |t| t.secret = [9; 32]).await.0);
    assert!(!answers(&door, |t| t.pin = [9; 32]).await.0);
    // A used ticket is as good as none.
    let used = door.ticket().unwrap();
    enter(HERE, &used).await.unwrap();
    let (port, count) = listener(used.port);
    let again = Ticket { port, ..used };
    assert!(
        timeout(Duration::from_secs(1), enter(HERE, &again))
            .await
            .is_err()
    );
    assert_eq!(count.load(Ordering::Relaxed), 0);

    // Raw packets that QUIC has to answer by its own rules: an unknown version
    // and an unknown connection.
    let stranger = UdpSocket::bind((HERE, 0)).unwrap();
    stranger
        .set_read_timeout(Some(Duration::from_millis(300)))
        .unwrap();
    let mut packet = vec![0x55; 1250];
    for start in [
        &[0xC0, 1, 2, 3, 4, 8][..],
        &[0xC0, 0, 0, 0, 1, 8],
        &[0xC0, 0, 0, 0, 1, 0],
        &[0x40],
        &[],
    ] {
        packet[..start.len()].copy_from_slice(start);
        if let [0xC0, .., to] = start {
            // The length of the second address: without it the packet is nonsense.
            packet[start.len() + usize::from(*to)] = 8;
        }
        let at = (HERE, used.port);
        stranger.send_to(&packet, at).unwrap();
        stranger.send_to(&packet[..30], at).unwrap();
        assert!(stranger.recv(&mut [0; 2048]).is_err(), "answered {start:?}");
        packet.fill(0x55);
    }
    visitors.abort();
}
