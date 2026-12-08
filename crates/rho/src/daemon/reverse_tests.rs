use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DaemonIdentity};
use tokio::io::AsyncReadExt;

use super::{opening, sort, Opened};

const MAC: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

/// What `sent` opens as: the machine a reverse channel is to, or none for
/// a client's, with what is left to read either way, or the error.
async fn opened(sent: Vec<u8>) -> Result<(Option<DaemonIdentity>, Vec<u8>), String> {
    let (opened, mut rest) = match sort(sent.as_slice())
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
// of it read, and takes one that opens with a reverse channel's line as
// that, to the machine it names, with what follows the line left to
// read; a line that only starts like one, or names no machine, is
// refused rather than served.
// Owner: daemon::reverse.
#[tokio::test]
async fn a_reverse_channel_is_told_from_a_client_by_its_opening_line() {
    let mac = DaemonIdentity::new(DaemonId::new(MAC).unwrap(), "mac");
    let hello = br#"{"jsonrpc":"2.0","id":1,"method":"rho/hello"}"#.to_vec();
    let reverse = [opening(&mac), hello.clone()].concat();
    let unended = b"rho-reverse-channel {\"id\":".to_vec();
    let nameless = b"rho-reverse-channel {\"id\":\"mac\",\"name\":\"mac\"}\n".to_vec();
    assert_eq!(
        (
            opened(hello.clone()).await,
            opened(reverse).await,
            opened(unended).await.is_err(),
            opened(nameless).await.is_err(),
            opened(Vec::new()).await,
        ),
        (
            Ok((None, hello.clone())),
            Ok((Some(mac), hello)),
            true,
            true,
            Ok((None, Vec::new())),
        )
    );
}
