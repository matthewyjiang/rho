use std::collections::BTreeSet;

use pretty_assertions::assert_eq;
use serde_json::json;

use super::*;
use crate::{ClientInfo, ClientRole, ProtocolVersion};

// Covers: a hello that offers compression, a codec a later minor adds
// among it, is still a hello to a daemon that reads only `HelloParams`,
// and reads to one that knows compression as the codecs it knows with the
// rest unknown, in the order offered, so neither daemon refuses a newer
// client's handshake.
// Owner: protocol hello compression.
#[test]
fn a_hello_offering_codecs_reads_on_daemons_old_and_new() {
    let params = HelloParams {
        protocol: ProtocolVersion { major: 0, minor: 1 },
        client: ClientInfo {
            name: "test".into(),
            version: "0".into(),
        },
        role: ClientRole::Frontend,
        capabilities: BTreeSet::new(),
        build: None,
    };
    let mut wire = serde_json::to_value(&params).unwrap();
    wire["compression"] = json!(["brotli", "zstd"]);

    assert_eq!(
        (
            serde_json::from_value::<HelloParams>(wire.clone()).unwrap(),
            serde_json::from_value::<HelloQuery>(wire).unwrap(),
        ),
        (
            params.clone(),
            HelloQuery::new(params).with_compression(vec![Compression::Unknown, Compression::Zstd]),
        )
    );
}
