//! The first look at every visitor, before iroh's relay sees him. The relay
//! would keep up to 1 MB for each connection while it is signed in. Here a
//! stranger gets one request of `HEAD` bytes and `SHORT` seconds.
use crate::{
    door::{Door, Visit},
    homes::Homes,
};
use anyhow::{Context, Result};
use http_body_util::Full;
use hyper::{Request, Response, StatusCode, body::Incoming, server::conn::http1, service::Service};
use hyper_util::rt::{TokioIo, TokioTimer};
use iroh_base::RelayUrl;
use iroh_relay::{
    http::ProtocolVersion,
    server::{
        ClientRateLimit, RelayUrls,
        http_server::{BytesBody, HyperError, RelayService, RelayServiceWithNotify},
        streams::MaybeTlsStream,
    },
};
use std::{num::NonZeroU32, pin::Pin, sync::Arc, time::Duration};
use tokio::{
    net::TcpListener,
    sync::{Notify, Semaphore},
    time::{sleep, timeout},
};

/// Room for the longest token, which has all devices of a computer.
const HEAD: usize = 16 << 10;
const SHORT: Duration = Duration::from_secs(5);
/// Requests that are read at a time. nginx has them complete.
const REQUESTS: usize = 256;
/// From the answer to the request until the key is proven.
const SIGN_IN: Duration = Duration::from_secs(10);

fn answer(status: StatusCode) -> Response<BytesBody> {
    let mut answer = Response::new(Box::new(Full::default()) as BytesBody);
    *answer.status_mut() = status;
    answer
}

/// Serves until the listener fails. `mbit`: the most one connection may send.
pub async fn serve(homes: Homes, url: &RelayUrl, listener: TcpListener, mbit: u32) -> Result<()> {
    let door = Arc::new(Door::new(homes));
    let bytes = NonZeroU32::new(mbit * 125_000).context("No bandwidth")?;
    let relay = RelayService::builder()
        .access(door.clone())
        // Whoever connects signs for this very address, so nobody can stand between.
        .relay_urls(RelayUrls::new([url.clone()])?)
        .min_protocol_version(ProtocolVersion::V3)
        .client_rx_ratelimit(ClientRateLimit::new(bytes))
        .build()?;
    let places = Arc::new(Semaphore::new(REQUESTS));
    let accept = async {
        loop {
            let place = places.clone().acquire_owned().await?;
            let stream = match listener.accept().await {
                Ok((stream, _)) => stream,
                Err(e) => {
                    eprintln!("{e}");
                    sleep(Duration::from_millis(100)).await;
                    continue;
                }
            };
            let on = Arc::new(Notify::new());
            let relay = RelayServiceWithNotify::with_timeout(relay.clone(), on, SIGN_IN);
            let look = Look(door.clone(), relay);
            tokio::spawn(async move {
                let request = http1::Builder::new()
                    .timer(TokioTimer::new())
                    .max_buf_size(HEAD)
                    .keep_alive(false)
                    .serve_connection(TokioIo::new(MaybeTlsStream::Plain(stream)), look)
                    .with_upgrades();
                let _ = timeout(SHORT, request).await;
                drop(place);
            });
        }
    };
    let watch = async {
        loop {
            sleep(Duration::from_secs(1)).await;
            for (key, id) in door.over() {
                relay.clients().disconnect(key, Some(id));
            }
        }
    };
    tokio::select! { end = accept => end, () = watch => Ok(()) }
}

struct Look(Arc<Door>, RelayServiceWithNotify);

impl Service<Request<Incoming>> for Look {
    type Response = Response<BytesBody>;
    type Error = HyperError;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, HyperError>> + Send>>;

    fn call(&self, mut request: Request<Incoming>) -> Self::Future {
        let first = match request.uri().path() {
            "/relay" => self.0.first(request.headers()),
            // iroh measures the way here with it.
            "/ping" => Err(StatusCode::OK),
            _ => Err(StatusCode::NOT_FOUND),
        };
        match first {
            Ok(visit) => {
                // The relay drops the request when the sign-in is over.
                request.extensions_mut().insert::<Arc<Visit>>(visit);
                Box::pin(self.1.call(request))
            }
            Err(status) => Box::pin(std::future::ready(Ok(answer(status)))),
        }
    }
}
