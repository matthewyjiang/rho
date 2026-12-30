use pretty_assertions::assert_eq;

use super::{AdvertisedAgents, AdvertisedChange};
use crate::agent::AgentCatalog;

fn advertised(entries: &[(&str, &str)]) -> AdvertisedAgents {
    AdvertisedAgents(
        entries
            .iter()
            .map(|(id, description)| ((*id).to_string(), (*description).to_string()))
            .collect(),
    )
}

// Covers: the parent is told exactly which advertised fields changed, and
// replaying those corrections reconstructs the new catalog (resume relies on it).
// Owner: agent catalog advertisement.
#[test]
fn changes_describe_and_replay_catalog_edits() {
    let before = advertised(&[("kept", "same"), ("gone", "old"), ("edited", "before")]);
    let after = advertised(&[("kept", "same"), ("edited", "after"), ("new", "fresh")]);

    let changes = before.changes_to(&after);

    assert_eq!(
        changes,
        vec![
            AdvertisedChange::Description {
                agent_id: "edited".into(),
                previous: "before".into(),
                description: "after".into(),
            },
            AdvertisedChange::Unavailable {
                agent_id: "gone".into(),
            },
            AdvertisedChange::Available {
                agent_id: "new".into(),
                description: "fresh".into(),
            },
        ]
    );
    let mut replayed = before.clone();
    for change in &changes {
        replayed.apply(change);
    }
    assert_eq!(replayed, after);
    assert_eq!(after.changes_to(&after), Vec::new());
}

// Covers: the built-in lead is a session's own agent and is not offered for
// delegation, but a user's own agent under that id, or the bot's, still is,
// as it was before rho shipped one.
// Owner: agent catalog advertisement.
#[test]
fn the_built_in_lead_is_not_advertised_but_a_users_own_is() {
    let root = tempfile::tempdir().unwrap();
    let advertised = |id: &str| {
        let catalog = AgentCatalog::discover_with_home(root.path(), Some(root.path())).unwrap();
        AdvertisedAgents::from_catalog(&catalog)
            .iter()
            .find(|(advertised, _)| *advertised == id)
            .map(|(_, description)| description.to_owned())
    };
    assert_eq!(advertised("lead"), None);

    let agents = root.path().join(".rho/agents");
    std::fs::create_dir_all(&agents).unwrap();
    for id in ["lead", "bot"] {
        let file = agents.join(format!("{id}.md"));
        std::fs::write(file, "---\ndescription: mine\n---\n").unwrap();
        assert_eq!(advertised(id), Some("mine".to_owned()), "{id}");
    }
}

// Covers: an agent that reports to the session that starts it runs only as
// a started session, so it is not offered for delegation.
// Owner: agent catalog advertisement.
#[test]
fn an_agent_that_reports_to_its_starter_is_not_advertised() {
    let root = tempfile::tempdir().unwrap();
    let agents = root.path().join(".rho/agents");
    std::fs::create_dir_all(&agents).unwrap();
    for (id, front_matter) in [("plain", ""), ("reporter", "starter_hears: reports\n")] {
        std::fs::write(
            agents.join(format!("{id}.md")),
            format!("---\ndescription: {id}\n{front_matter}---\n"),
        )
        .unwrap();
    }
    let catalog = AgentCatalog::discover_with_home(root.path(), Some(root.path())).unwrap();
    let offered = |id: &str| {
        AdvertisedAgents::from_catalog(&catalog)
            .iter()
            .any(|(advertised, _)| advertised == id)
    };

    assert_eq!([offered("plain"), offered("reporter")], [true, false]);
}
