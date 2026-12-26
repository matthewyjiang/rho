//! The HTTP servers of their own (`rho daemon serve --http` and `rho mcp
//! serve --http`) beside a daemon, through the real binary.

use pretty_assertions::assert_eq;
use tokio_tungstenite::tungstenite::{self, client::IntoClientRequest, http::HeaderValue};

use super::{serve_http::spawn_bridge, sessions::Sandbox};

/// The status the bridge at `address` answers a device's WebSocket with,
/// and what it says when it refuses it.
async fn dial(address: &str, token: &str) -> (u16, String) {
    let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
    request.headers_mut().insert(
        "authorization",
        HeaderValue::from_str(&format!("Bearer {token}")).unwrap(),
    );
    match tokio_tungstenite::connect_async(request).await {
        Ok((_, response)) => (response.status().as_u16(), String::new()),
        Err(tungstenite::Error::Http(response)) => {
            let said = response.body().as_deref().unwrap_or_default();
            (
                response.status().as_u16(),
                String::from_utf8_lossy(said).into_owned(),
            )
        }
        Err(error) => panic!("the bridge does not answer: {error}"),
    }
}

// Covers: a device that dials again right after `rho daemon stop` started
// the daemon again through the bridge, so a person could not stop rho while
// a paired app was open. Now it stays stopped until a person starts it.
// Owner: the bridge's way to the daemon, through the actual binary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bridge_starts_no_daemon_a_person_stopped() {
    let sandbox = Sandbox::new();
    let run = async |args: &[&str]| {
        let output = tokio::process::Command::from(sandbox.rho("fixed"))
            .args(args)
            .stdout(std::process::Stdio::piped())
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "{args:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let token = run(&["daemon", "token", "rotate", "desk"]).await;
    let token = token.trim();
    let (_bridge, address) = spawn_bridge(&sandbox, "127.0.0.1:0").await;
    // With none stopped, the device's own request starts the daemon.
    assert_eq!(dial(&address, token).await.0, 101);

    run(&["daemon", "stop"]).await;
    let (status, said) = dial(&address, token).await;
    assert_eq!(status, 503);
    assert!(said.contains("rho daemon start"), "{said}");
    assert!(sandbox.stream().await.is_none(), "the bridge started one");

    run(&["daemon", "start"]).await;
    assert_eq!(dial(&address, token).await.0, 101);
}

// Covers: `rho daemon service off` read as if nobody could connect any more
// while a bridge of its own went on serving, so a person who shut others out
// was wrong to trust it. It names the bridge and its address, with a daemon
// and without one, and nothing once the bridge ended.
// Owner: the command's look for old servers, through the actual binary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_off_names_a_bridge_that_still_serves() {
    let sandbox = Sandbox::new();
    let off = async || {
        let output = tokio::process::Command::from(sandbox.rho("fixed"))
            .args(["daemon", "service", "off"])
            .stdout(std::process::Stdio::piped())
            .output()
            .await
            .unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    let (mut bridge, address) = spawn_bridge(&sandbox, "127.0.0.1:0").await;
    let without_daemon = off().await;
    let _daemon = sandbox.start_daemon("fixed").await;
    let with_daemon = off().await;
    bridge.kill().await.unwrap();
    let ended = off().await;

    let serves =
        format!("service off\nrho daemon serve --http still accepts connections on {address}\n");
    assert_eq!(
        (without_daemon, with_daemon, ended),
        (serves.clone(), serves, "service off\n".to_owned())
    );
}
