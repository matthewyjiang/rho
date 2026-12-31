use pretty_assertions::assert_eq;
use rho_protocol::{DaemonId, DaemonIdentity};
use serde_json::{json, Value};

use super::*;
use crate::app::session_control::{Grant, Holder, Limits, MachineReach};
use rho_other_agents::grant_limits::Workspaces;
use rho_sessions::caller_context::{Access, CallerContext, Scope};

// Covers: a started lead's folder is named by the rule rho-ui names the
// leads a person opens by.
// Owner: session-control lead folder.
#[test]
fn a_first_prompt_names_the_leads_folder() {
    let table = [
        ("Fix the parser!", "fix-the-parser"),
        ("  --Ship v2.0 -- now?? ", "ship-v2-0-now"),
        ("Café crème", "caf-cr-me"),
        // Cut at the last word that fits in 40.
        (
            "Add SSH remote daemon support for many machines",
            "add-ssh-remote-daemon-support-for-many",
        ),
        // A first word longer than 40 is cut in it.
        (
            "Pneumonoultramicroscopicsilicovolcanoconiosis research",
            "pneumonoultramicroscopicsilicovolcanocon",
        ),
        ("日本語のテキスト", "lead"),
        ("", "lead"),
    ];
    assert_eq!(
        table.map(|(text, _)| (text, slug(text))),
        table.map(|(text, name)| (text, name.to_owned()))
    );
}

// Covers: only a lead on this machine, in no worktree, may leave
// `workspace` out, so no other start is put in a folder nobody named; a
// named folder is taken as meant, a lead's included. No other start takes
// `projects`.
// Owner: session-control lead folder.
#[test]
fn only_a_lead_on_this_machine_may_leave_its_workspace_out() {
    let there = Target::Peer(DaemonIdentity::new(
        DaemonId::new("6ba7b810-9dad-11d1-80b4-00c04fd430c8").unwrap(),
        "mac",
    ));
    let here = Target::Local;
    let lead_folder = || Some(Asked::LeadFolder("ship-it".into()));
    let table = [
        (json!({"agent": "lead"}), &here, lead_folder()),
        (json!({"agent": "lead"}), &there, None),
        (json!({"agent": "lead", "worktree": true}), &here, None),
        (json!({"agent": "orchestrator"}), &here, None),
        (json!({}), &here, None),
        (
            json!({"workspace": "/repo", "projects": ["/api"]}),
            &here,
            None,
        ),
        (
            json!({"agent": "lead", "workspace": "/repo", "projects": ["/api"]}),
            &there,
            None,
        ),
        (
            json!({"agent": "lead", "workspace": "/repo", "worktree": true}),
            &here,
            Some(Asked::Named(Path::new("/repo"))),
        ),
        (
            json!({"agent": "lead", "workspace": "/repo"}),
            &there,
            Some(Asked::Named(Path::new("/repo"))),
        ),
    ];
    for (mut arguments, target, expected) in table {
        arguments["prompt"] = Value::from("Ship it");
        let params: NewParams = serde_json::from_value(arguments.clone()).unwrap();
        assert_eq!(
            asked(&params, target).ok(),
            expected,
            "{arguments} {target:?}"
        );
    }
}

/// Folders in `.0` for calls that only propose one, always the same.
struct Proposing(PathBuf);

impl LeadFolders for Proposing {
    fn root(&self) -> PathBuf {
        self.0.clone()
    }

    fn first_free(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }

    fn make(&self, _: &str) -> Result<PathBuf, RpcError> {
        unreachable!("proposing makes nothing")
    }

    fn remove_empty(&self, _: &Path) -> Result<(), RpcError> {
        unreachable!("proposing removes nothing")
    }
}

// Covers: a caller limited to folders gets a lead's folder only where its
// grant reaches the whole of `leads`: one that reaches a single lead's
// folder is refused too, since the name that is free may be another.
// Owner: session-control lead folder.
#[test]
fn a_leads_folder_is_proposed_only_within_the_grant() {
    let proposed = |workspaces| {
        let grant = Grant {
            holder: Holder::Token("ci".into()),
            scope: Scope::of(Access::Write, workspaces),
            machines: MachineReach::none(),
        };
        let context = CallerContext {
            depth: 0,
            scope: Scope::FULL,
        };
        let caller = Caller::new(grant, &context, Default::default(), Limits::NONE);
        let folders = Arc::new(Proposing("/home/.rho/leads".into()));
        LeadFolder::propose_in(folders, &caller, "ship-it".into())
            .map(|folder| folder.proposed)
            .ok()
    };
    let only = |folder: &str| Workspaces::Only(vec![folder.into()]);
    let given = Some(PathBuf::from("/home/.rho/leads/ship-it"));

    assert_eq!(
        [
            proposed(Workspaces::Any),
            proposed(only("/home/.rho")),
            proposed(only("/home/.rho/leads")),
            proposed(only("/home/.rho/leads/ship-it")),
            proposed(only("/home/projects")),
        ],
        [given.clone(), given.clone(), given, None, None]
    );
}
