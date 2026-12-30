use std::{collections::BTreeMap, path::PathBuf};

use pretty_assertions::assert_eq;
use rho_protocol::{ControlFailureKind, DaemonId, DaemonIdentity, SessionAddress, SessionId};

use super::{MachineError, Routed, Target, PEER_TIMEOUT};
use crate::app::{
    mesh::supervisor::LinkUnavailable,
    session_control::{ControlError, Grant, Holder, MachineReach},
};
use rho_other_agents::grant_limits::Workspaces;
use rho_sessions::{
    app::session_address::Addressed,
    caller_context::{Access, Scope},
};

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

fn machine(name: &str) -> DaemonIdentity {
    DaemonIdentity::new(
        DaemonId::new(format!("67e55044-10b1-426f-9247-bb680e5fe0c{}", name.len())).unwrap(),
        name,
    )
}

fn grant(holder: Holder, workspaces: Workspaces, machines: MachineReach) -> Grant {
    Grant {
        holder,
        scope: Scope::of(Access::Write, workspaces),
        machines,
    }
}

// Covers: a grant reaches another machine as its reach says: a session's
// or a stdio server's every machine, in any folder, unless it is held to
// folders, which are this machine's paths; a token only the machines it
// names, by link name or daemon id, in the folders named for it (every
// one named for a machine named both ways), and of no other machine may
// it learn the name, the refusal naming the flag to give it.
// Owner: session control's router (machine reach).
#[test]
fn a_grant_reaches_the_machines_its_reach_names() {
    let (mac, lab) = (machine("mac"), machine("lab-gpu"));
    let session = Holder::Session(SessionId::new("s"));
    let token = Holder::Token("grok".into());
    let only = |paths: &[&str]| Workspaces::Only(paths.iter().map(PathBuf::from).collect());
    let named = MachineReach::Named(BTreeMap::from([
        ("mac".to_owned(), only(&["/src"])),
        (mac.id.to_string(), only(&["/opt"])),
    ]));
    let grants = [
        grant(session.clone(), Workspaces::Any, MachineReach::Scoped),
        grant(session, only(&["/here"]), MachineReach::Scoped),
        grant(token.clone(), only(&["/here"]), named),
        grant(token, only(&["/here"]), MachineReach::none()),
    ];
    let reached: Vec<_> = grants
        .iter()
        .map(|grant| {
            [&mac, &lab].map(|peer| {
                (
                    super::names(&grant, peer),
                    super::folders_on(&grant, peer).map_err(|error| error.to_string()),
                )
            })
        })
        .collect();

    let folders = |machine: &str| {
        format!(
            "a grant limited to folders reaches this machine's sessions only, never {machine}'s"
        )
    };
    assert_eq!(
        reached,
        vec![
            [(true, Ok(Workspaces::Any)), (true, Ok(Workspaces::Any))],
            [(true, Err(folders("mac"))), (true, Err(folders("lab-gpu")))],
            [
                (true, Ok(only(&["/opt", "/src"]))),
                (
                    false,
                    Err(format!(
                        "token \"grok\" reaches only {}, mac of the other machines; give it `--machine lab-gpu` (`rho mcp token rotate`)",
                        mac.id
                    ))
                ),
            ],
            [
                (false, Err("token \"grok\" reaches no other machine; give it `--machine mac` (`rho mcp token rotate`)".to_owned())),
                (false, Err("token \"grok\" reaches no other machine; give it `--machine lab-gpu` (`rho mcp token rotate`)".to_owned())),
            ],
        ]
    );
}

// Covers: a call another machine can never take, a sessionless caller's
// start there (`NoStarter`), a token's call of a machine it does not
// reach, and a machine that unlinked this one included, is a
// `machine_refused` failure, which front ends never retry; a machine slow
// to answer, asleep, whose link dropped mid-call, or not yet known as this
// daemon starts and reads its links, is `machine_unavailable`, and a
// session another call reads over the link `busy`, which pass.
// Owner: session control's failure kinds (`rho/session_control/act`).
#[test]
fn a_machine_refusal_is_told_apart_from_one_that_passes() {
    let errors = [
        MachineError::NoStarter {
            machine: "mac".into(),
        },
        MachineError::Token {
            holder: Holder::Token("grok".into()),
            machine: "mac".into(),
            reaches: Vec::new(),
        },
        MachineError::TimedOut {
            machine: "mac".into(),
            after: PEER_TIMEOUT,
        },
        MachineError::Busy {
            machine: "mac".into(),
            session: SessionId::new("s"),
        },
        MachineError::Unavailable(LinkUnavailable::Unlinked {
            machine: "mac".into(),
            since: 0,
        }),
        MachineError::Unavailable(LinkUnavailable::Asleep {
            machine: "mac".into(),
            since: 0,
        }),
        MachineError::Unavailable(LinkUnavailable::NotReadYet),
        MachineError::Dropped {
            machine: "mac".into(),
            did: "opened the session",
        },
    ];
    assert_eq!(
        errors.map(|error| ControlError::from(error).kind()),
        [
            ControlFailureKind::MachineRefused,
            ControlFailureKind::MachineRefused,
            ControlFailureKind::MachineUnavailable,
            ControlFailureKind::Busy,
            ControlFailureKind::MachineRefused,
            ControlFailureKind::MachineUnavailable,
            ControlFailureKind::MachineUnavailable,
            ControlFailureKind::MachineUnavailable,
        ]
    );
}
