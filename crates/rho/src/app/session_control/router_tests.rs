use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DaemonIdentity, SessionAddress, SessionId};

use super::{Routed, Target};
use crate::app::mesh::addressed::Addressed;

// Covers: a session of another machine is shown qualified by that machine's
// name and counted by its address, and one of this machine bare and by id.
// Owner: session control's router.
#[test]
fn a_routed_session_names_its_machine() {
    let mac = DaemonIdentity::new(
        DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap(),
        "mac",
    );
    let session = SessionId::new("0190f5e2-aaaa");
    let there = Routed {
        target: Target::Peer(mac.clone()),
        session: session.clone(),
    };
    let address = SessionAddress::new(mac.id, session.clone());
    assert_eq!(
        (there.shown(), there.address(), there.addressed()),
        (
            SessionId::new("mac:0190f5e2-aaaa"),
            Some(address.clone()),
            Some(Addressed::There(address)),
        )
    );
    let here = Routed {
        target: Target::Local,
        session: session.clone(),
    };
    assert_eq!(
        (here.shown(), here.address(), here.addressed()),
        (
            session,
            None,
            Some(Addressed::Here(
                rho_sdk::SessionId::from_string("0190f5e2-aaaa").unwrap()
            )),
        )
    );
}
