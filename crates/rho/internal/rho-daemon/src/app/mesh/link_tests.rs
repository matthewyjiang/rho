use pretty_assertions::assert_eq;
use rho_protocol::{CodePairing, DaemonId, DaemonIdentity, ProtocolVersion, PROTOCOL_VERSION};
use tokio::{
    io::{AsyncReadExt as _, AsyncWriteExt as _},
    net::TcpListener,
};

use super::{older_of, redeem, LinkFailed, Redeeming, PROTOCOL_HEADER};

// Covers: of two machines being linked whose rhos speak different
// protocols, the one with the older rho is named, whichever redeems the
// code: one that names no protocol is from before 4.0, so older. Two that
// speak the same one link.
// Owner: mesh::link.
#[test]
fn the_machine_with_the_older_rho_is_named() {
    let ProtocolVersion { major, minor } = PROTOCOL_VERSION;
    let cases = [
        (Some(PROTOCOL_VERSION), None),
        (None, Some("mac")),
        (Some(ProtocolVersion::new(0, 1)), Some("mac")),
        (Some(ProtocolVersion::new(major, minor + 1)), Some("here")),
        (Some(ProtocolVersion::new(major + 1, 0)), Some("here")),
    ];
    for (protocol, older) in cases {
        assert_eq!(older_of("here", "mac", protocol), older, "{protocol:?}");
    }
}

// Covers: a bridge that refuses this machine's protocol has the
// older rho named by the protocol it says it speaks, never by its own text:
// one that names no protocol is from before 4.0, and blames this machine.
// Owner: mesh::link.
#[tokio::test]
async fn a_refused_link_names_the_older_machine() {
    let newer = ProtocolVersion::new(PROTOCOL_VERSION.major + 1, 0);
    let newer = serde_json::to_string(&newer).unwrap();
    for (header, older) in [
        (String::new(), "mac"),
        (format!("{PROTOCOL_HEADER}: {newer}\r\n"), "here"),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let answer = format!(
            "HTTP/1.1 426 Upgrade Required\r\n{header}content-length: 15\r\nconnection: close\r\n\r\nupdate rho here"
        );
        let bridge = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // The whole request, so that closing resets nothing.
            let mut request = Vec::new();
            while !request.ends_with(b"}}") {
                assert_ne!(stream.read_buf(&mut request).await.unwrap(), 0);
            }
            stream.write_all(answer.as_bytes()).await.unwrap();
        });
        let id = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        let code = "rho_code_0123456789abcdef0123456789abcdef".parse().unwrap();
        let refused = redeem(
            &CodePairing::new(url.parse().unwrap(), code, "mac"),
            &id,
            Redeeming {
                this: DaemonIdentity::new(id.clone(), "here"),
                url: None,
            },
        )
        .await
        .map(drop)
        .unwrap_err();
        bridge.await.unwrap();
        assert_eq!(
            refused.to_string(),
            LinkFailed::outdated(older).to_string(),
            "{header}"
        );
    }
}
