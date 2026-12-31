use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DaemonIdentity};
use tokio::io::AsyncReadExt;

use super::{opening, sort, Opened, ReverseKey};

const MAC: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";
const KEY: &str = "5f2b9c0e7d1a4b3c8e6f0a2d4c6e8f1a3b5d7f9e1c3a5b7d9f0e2c4a6b8d0f1e";

/// What `sent` opens as, to the daemon whose key is [`KEY`]: the machine a
/// reverse channel is to, or none for a client's, with what is left to
/// read either way, or the error.
async fn opened(sent: Vec<u8>) -> Result<(Option<DaemonIdentity>, Vec<u8>), String> {
    let (opened, mut rest) = match sort(sent.as_slice(), &ReverseKey::of(KEY))
        .await
        .map_err(|error| error.to_string())?
    {
        Opened::Client(stream) => (None, stream),
        Opened::Reverse { peer, stream } => (Some(peer), stream),
    };
    let mut left = Vec::new();
    rest.read_to_end(&mut left).await.unwrap();
    Ok((opened, left))
}

// Covers: the daemon serves a protocol client's connection with nothing
// of it read, and takes one that opens with a reverse channel's line,
// carrying its key, as that, to the machine it names, with what follows
// the line left to read. A line that only starts like one, names no
// machine, or lacks the key, as a linked machine's relayed first frame
// would, is refused rather than taken or served.
// Owner: daemon::reverse.
#[tokio::test]
async fn a_reverse_channel_is_told_from_a_client_by_its_keyed_opening_line() {
    let mac = DaemonIdentity::new(DaemonId::new(MAC).unwrap(), "mac");
    let hello = br#"{"jsonrpc":"2.0","id":1,"method":"rho/hello"}"#.to_vec();
    let reverse = [opening(&ReverseKey::of(KEY), &mac), hello.clone()].concat();
    let forged = [
        br#"rho-reverse-channel {"id":"67e55044-10b1-426f-9247-bb680e5fe0c8","name":"mac"}"#
            .to_vec(),
        b"\n".to_vec(),
    ]
    .concat();
    let wrong_key = opening(&ReverseKey::of(&KEY.replace('5', "6")), &mac);
    let unended = b"rho-reverse-channel {\"id\":".to_vec();
    let nameless = format!("rho-reverse-channel {KEY} {{\"id\":\"mac\",\"name\":\"mac\"}}\n");
    assert_eq!(
        (
            opened(hello.clone()).await,
            opened(reverse).await,
            opened(forged).await.is_err(),
            opened(wrong_key).await.is_err(),
            opened(unended).await.is_err(),
            opened(nameless.into_bytes()).await.is_err(),
            opened(Vec::new()).await,
        ),
        (
            Ok((None, hello.clone())),
            Ok((Some(mac), hello)),
            true,
            true,
            true,
            true,
            Ok((None, Vec::new())),
        )
    );
}
