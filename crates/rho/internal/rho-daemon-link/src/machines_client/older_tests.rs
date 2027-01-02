use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DaemonIdentity, LinkGrant, LinkedMachine};

use super::{ssh_host, update_args, NotUpdated};

// Covers: a linked machine lands on the side this one is on, and one that
// can't is told apart before anything runs there.
// Owner: updating a linked machine.
#[test]
fn an_older_machine_follows_this_ones_side() {
    let cases = [
        ("3.30.0", "4.0.0", Ok("update")),
        ("3.46.0", "4.0.0", Ok("update --stable")),
        ("4.0.0-beta.1", "4.0.0", Ok("update --stable")),
        ("3.46.0", "4.0.0-beta.2", Ok("update --beta")),
        ("3.45.1", "4.0.0-beta.2", Err(NotUpdated::NoBetaThere)),
    ];
    for (there, this, args) in cases {
        assert_eq!(update_args(there, this), args, "{there} from {this}");
    }
}

// Covers: the person's own name for a machine in their ssh config wins over
// the address of its bridge, which may be another than ssh's.
// Owner: updating a linked machine.
#[test]
fn ssh_goes_to_the_configs_host_of_that_name_else_to_the_bridges() {
    let hosts = ["lab".to_owned(), "node0".to_owned()];
    let cases = [
        ("Node0", "ws://100.64.0.2:8766/ws", "node0"),
        ("mac", "wss://mac.example.com/rho/ws", "mac.example.com"),
        ("nas", "ws://[fd00::2]:8766/ws", "fd00::2"),
    ];
    for (name, url, host) in cases {
        let id = DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        let identity = DaemonIdentity::new(id, name);
        let mut machine =
            LinkedMachine::new(identity, name, LinkGrant::default(), /*linked_at*/ 0);
        machine.url = Some(url.to_owned());
        assert_eq!(ssh_host(&machine, &hosts).as_deref(), Some(host));
    }
}
