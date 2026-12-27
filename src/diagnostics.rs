//! Local end-to-end smoke check. No remote input, file output, or external network.
use crate::{
    Profile, auth,
    capture::{self, Display, Source},
    client, host,
    input::Controller,
};
use anyhow::{Context, Result, ensure};
use ironrdp_session::ActiveStageOutput;
use std::sync::{Arc, atomic::Ordering};
use std::time::{Duration, Instant};
use tokio::{net::TcpListener, time::timeout};

const EMPTY: Duration = Duration::from_secs(8);

pub async fn roundtrip() -> Result<()> {
    timeout(Duration::from_secs(30), Box::pin(run()))
        .await
        .context("Desktop check timed out")?
}

async fn run() -> Result<()> {
    let profile = Profile::Slow;
    let size = capture::dimensions(profile)?;
    let display = Display {
        layout: crate::layout::Layout::new(size),
        max_kbps: None,
        profile,
        source: Source::Desktop,
        bytes: Arc::default(),
        metrics: Arc::default(),
        started: Arc::default(),
        refresh: Arc::default(),
        graphics: Default::default(),
    };
    let bytes = display.bytes.clone();
    let identity = auth::identity()?;
    let password = format!("{:032x}", rand::random::<u128>());
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let options = client::Options {
        host: "127.0.0.1".into(),
        port: listener.local_addr()?.port(),
        pin: Some(identity.pin),
        profile,
        size: None,
        password: password.clone(),
        user: "breeze".into(),
        domain: None,
        udp: false,
        clipboard: false,
        sound: false,
        pictures: false,
        pictures_in: None,
        saver: false,
    };
    let started = Instant::now();
    let host = async {
        let (tcp, _) = listener.accept().await?;
        drop(listener);
        host::connection(
            tcp,
            &identity,
            password.into(),
            Controller::new(false, display.layout.clone())?,
            display,
            &host::Control::default(),
            #[cfg(target_os = "macos")]
            false,
        )
        .await
    };
    let viewer = async {
        let mut session = client::connect(options).await?;
        ensure!(
            session.image.width() == size.width && session.image.height() == size.height,
            "Unexpected desktop size"
        );
        let (width, height) = (usize::from(size.width), usize::from(size.height));
        let mut drawn = vec![false; width * height];
        let mut remaining = drawn.len();
        // The graphics pipeline starts with an empty picture. That is no desktop
        // yet, so a picture of one colour gets some time to become one.
        let mut empty = None::<Instant>;
        loop {
            if remaining == 0 {
                let since = empty.get_or_insert_with(Instant::now).elapsed();
                match capture::check_content(session.image.data()) {
                    Err(e) if since > EMPTY => return Err(e),
                    Err(_) => {}
                    Ok(()) => break,
                }
            }
            let next = match timeout(Duration::from_secs(1), session.read()).await {
                Err(_) if remaining == 0 => continue,
                Err(_) => session.read().await,
                Ok(next) => next,
            };
            let outputs = next.context(
                "Desktop stream ended before the first full image. Run breezerdp check on the host.",
            )?;
            for output in &outputs {
                if let ActiveStageOutput::GraphicsUpdate(rect) = output {
                    let right = usize::from(rect.right).min(width - 1);
                    let bottom = usize::from(rect.bottom).min(height - 1);
                    for y in usize::from(rect.top)..=bottom {
                        for x in usize::from(rect.left)..=right {
                            if !std::mem::replace(&mut drawn[y * width + x], true) {
                                remaining -= 1;
                            }
                        }
                    }
                }
            }
            session.outputs(outputs).await?;
        }
        println!(
            "Decoded the full {width} x {height} desktop over loopback in {:.2} s. {} host bytes including setup. No pixels saved.",
            started.elapsed().as_secs_f64(),
            bytes.load(Ordering::Relaxed)
        );
        session.close().await?;
        Ok::<(), anyhow::Error>(())
    };
    let (a, b) = tokio::join!(Box::pin(host), Box::pin(viewer));
    b?;
    a
}
