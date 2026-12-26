//! Other programs with our host.
use super::session::with_host;
use crate::client;
use std::time::Duration;
use tokio::time::sleep;

/// FreeRDP does not know the channel for tickets.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs xfreerdp3 and an X display"]
async fn another_client_does_not_mind() {
    let stays = |options: client::Options| async move {
        let mut client = std::process::Command::new("xfreerdp3")
            .arg(format!("/v:127.0.0.1:{}", options.port))
            .arg(format!("/p:{}", options.password))
            .args(["/u:breeze", "/cert:ignore"])
            .spawn()
            .unwrap();
        sleep(Duration::from_secs(12)).await;
        let ended = client.try_wait().unwrap();
        let _ = client.kill();
        let _ = client.wait();
        ended
    };
    assert_eq!(with_host((1024, 768), stays).await, None, "it has left");
}
