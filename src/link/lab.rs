//! Only for the tests in network namespaces: pairs with a link and carries a
//! local port, where the viewer would carry itself.
use super::{
    dial::{self, Far, State},
    keys,
    pair::Link,
    way,
};
use anyhow::Result;
use tokio::{net::TcpListener, sync::watch};

pub async fn run(link: &str, listen: &str) -> Result<()> {
    let link = Link::read(link)?;
    let device = keys::key(&super::folder()?.join("device.key"))?;
    let (pass, name) = way::pair(&link, &device, "Lab").await?;
    println!("paired with {name}");
    let far = Far {
        home: link.home,
        server: link.server,
        udp: link.udp,
        pass,
    };
    let listener = TcpListener::bind(listen).await?;
    loop {
        let (stream, _) = listener.accept().await?;
        stream.set_nodelay(true)?;
        let (from, to) = stream.into_split();
        let (tell, mut told) = watch::channel(State::Opening);
        tokio::spawn(async move {
            while told.changed().await.is_ok() {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                println!(
                    "{:.3} {:?}",
                    now.unwrap_or_default().as_secs_f64(),
                    *told.borrow()
                );
            }
        });
        let (far, device) = (far.clone(), device.clone());
        tokio::spawn(async move {
            let end = dial::run(far, &device, from, to, &tell, |_| ()).await;
            println!("ends: {end:?}");
        });
    }
}
