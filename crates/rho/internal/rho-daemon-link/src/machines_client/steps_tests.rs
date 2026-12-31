use rho_protocol::{DaemonId, DaemonIdentity, LinkGrant, LinkState, LinkedMachine};

use super::{linked_already, LinkFailure};

// Covers: a machine that unlinked this one is not reported as linked when a
// person links it again, as the daemon keeps the ended link until they
// unlink it here.
// Owner: the steps of linking.
#[test]
fn a_link_the_other_machine_ended_is_not_linked_already() {
    let id = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
    let machine = LinkedMachine::new(
        DaemonIdentity::new(id, "lab"),
        "lab",
        LinkGrant::default(),
        /*linked_at*/ 0,
    );
    assert!(linked_already(&machine).is_ok());
    let ended = machine.with_state(LinkState::Unlinked { since: 0 });
    assert!(matches!(linked_already(&ended), Err(LinkFailure::Other(_))));
}
