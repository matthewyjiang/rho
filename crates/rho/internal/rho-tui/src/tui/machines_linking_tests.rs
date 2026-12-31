use pretty_assertions::assert_eq;

use rho_protocol::{CodePairing, DaemonId};

use super::LinkTarget;

// Covers: a typed line that ssh would read as an option never reaches it,
// and a code for a device is refused before anything is asked.
// Owner: the Machines page's input.
#[test]
fn a_typed_target_is_a_host_or_a_link_code() {
    assert_eq!(
        LinkTarget::parse(" me@node0 "),
        Ok(LinkTarget::Host("me@node0".into()))
    );
    for refused in [
        "",
        "-oProxyCommand=true",
        "node0 -v",
        "node0\nSHA256:x",
        "node0\u{1b}[E",
        "rho_pair_2_none",
    ] {
        assert!(LinkTarget::parse(refused).is_err(), "{refused:?}");
    }
}

// Covers: the name in another machine's link code draws no line of its own
// on the pages about it, such as a false host key.
// Owner: the Machines page's input.
#[test]
fn a_link_codes_name_stays_on_one_line() {
    let code = CodePairing::new(
        "ws://100.101.102.103:8766/ws".parse().unwrap(),
        format!("rho_code_{:032x}", 7).parse().unwrap(),
        "node0\nSHA256:x\r\u{1b}[E",
    )
    .for_link(DaemonId::new("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap());
    let name = LinkTarget::parse(&code.to_string()).unwrap().name();
    assert_eq!(name, "node0\\nSHA256:x\\r\\u{1b}[E");
}
