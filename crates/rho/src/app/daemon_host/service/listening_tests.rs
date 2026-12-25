use pretty_assertions::assert_eq;

use super::*;

const OVERLAY: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 9);

fn overlay() -> Option<Overlay> {
    Some(Overlay {
        ip: OVERLAY,
        fqdn: Some("mac.tail.example".to_owned()),
    })
}

fn entry(ip: Ipv4Addr, serves: Serves) -> ListenAddress {
    ListenAddress {
        address: SocketAddr::from((ip, 8766)),
        serves,
        url: None,
        allowed_hosts: if ip == OVERLAY {
            overlay().unwrap().names()
        } else {
            Vec::new()
        },
        allowed_origins: Vec::new(),
        environment: None,
    }
}

/// What [`add`] leaves of the addresses `there`, with the port taken on
/// `taken`; `None` where it refused.
fn added(
    there: Vec<ListenAddress>,
    mcp_apart: bool,
    taken: &[Ipv4Addr],
) -> Option<Vec<ListenAddress>> {
    let mut record = ListenRecord {
        addresses: there,
        ..ListenRecord::default()
    };
    let wanted = SocketAddr::from((OVERLAY, 8766));
    let added = add(&mut record, wanted, &overlay(), mcp_apart, |address| {
        if taken.iter().any(|ip| address.ip() == *ip) {
            Err(io::ErrorKind::AddrInUse.into())
        } else {
            Ok(())
        }
    });
    match added {
        Ok(()) => Some(record.addresses),
        Err(error) => error.downcast::<Taken>().map(|_| None).unwrap(),
    }
}

// Covers: pairing opens the overlay's address, and loopback on a machine
// that listened nowhere, unless another program has it there. MCP comes along
// only where nothing serves it, what was set stays, and a taken port refuses.
// Owner: daemon_host::service::listening.
#[test]
fn pairing_adds_what_is_missing() {
    use Serves::{Both, Bridge, Mcp};
    let local = Ipv4Addr::LOCALHOST;
    let both = vec![entry(OVERLAY, Both), entry(local, Both)];
    let bridges = vec![entry(OVERLAY, Bridge), entry(local, Bridge)];
    let after_token = vec![entry(local, Both), entry(OVERLAY, Bridge)];
    let cases = [
        (vec![], false, vec![], Some(both.clone())),
        (vec![], false, vec![local], Some(vec![entry(OVERLAY, Both)])),
        (vec![], true, vec![], Some(bridges)),
        (vec![], false, vec![OVERLAY], None),
        (
            vec![entry(local, Both)],
            false,
            vec![local],
            Some(after_token),
        ),
        (both.clone(), false, vec![OVERLAY, local], Some(both)),
        (vec![entry(OVERLAY, Mcp)], false, vec![], None),
    ];
    for (there, mcp_apart, taken, expected) in cases {
        assert_eq!(
            added(there.clone(), mcp_apart, &taken),
            expected,
            "{there:?} {mcp_apart} {taken:?}"
        );
    }
}
