use std::fs;

use pretty_assertions::assert_eq;
use rho_providers::model::{Message, ModelIdentity};

use super::super::{persistence::MIN_SESSION_VERSION, tree::SessionTree, Session, SESSION_VERSION};

// Covers: fresh delegated rebinding commits its identity, the root's it
// replaces, and initial state together for every supported header, survives
// resume and later appends, and cannot rewrite history.
// Owner: session agent identity.
#[test]
fn fresh_agent_identity_rewrite_preserves_append_and_resume() {
    for version in MIN_SESSION_VERSION..=SESSION_VERSION {
        let root = tempfile::tempdir().unwrap();
        let cwd = tempfile::tempdir().unwrap();
        let session =
            Session::create_in_root_with_agent(root.path(), cwd.path(), "root", "old").unwrap();
        // An older-format session with no conversation can still receive its
        // first delegated binding. Its new snapshot must use a readable format.
        let mut header = super::read_header(&session.path).unwrap();
        let super::SessionEntry::Session {
            version: stored_version,
            ..
        } = &mut header
        else {
            panic!("expected session header");
        };
        *stored_version = version;
        fs::write(
            &session.path,
            format!("{}\n", serde_json::to_string(&header).unwrap()),
        )
        .unwrap();
        // Prime the tree cache before replacing the header.
        session.cache_loaded_tree(SessionTree::load(&session.path).unwrap());
        assert_eq!(session.delegated_agent_id().unwrap(), None);
        let snapshot = session
            .snapshot_for_resume(
                ModelIdentity::new("test", "test", "selected"),
                "cache".into(),
            )
            .unwrap()
            .with_metadata("test-selection", "selected");
        session
            .rebind_fresh_delegated_agent("restricted-child", "new-fingerprint", Some(&snapshot))
            .unwrap();
        let expected_identity = Some(("restricted-child".into(), "new-fingerprint".into()));
        // The root moves aside, so a reload can cap the child at its tools.
        let expected_root = Some(super::SavedAgent {
            id: "root".into(),
            fingerprint: "old".into(),
        });
        assert_eq!(session.stored_agent_identity().unwrap(), expected_identity);
        assert_eq!(session.root_agent().unwrap(), expected_root);
        assert_eq!(
            session.delegated_agent_id().unwrap(),
            Some("restricted-child".into())
        );
        assert_eq!(
            session.session_metadata("test-selection").unwrap(),
            Some("selected".into())
        );
        // A restart before any turn checkpoint must see both binding halves.
        let (reopened, _) =
            Session::open_by_id_in_root(root.path(), cwd.path(), session.id()).unwrap();
        assert_eq!(reopened.stored_agent_identity().unwrap(), expected_identity);
        assert_eq!(reopened.root_agent().unwrap(), expected_root);
        assert_eq!(
            reopened.session_metadata("test-selection").unwrap(),
            Some("selected".into())
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&session.path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }

        let message = Message::user_text("retained task");
        session.append_message(&message).unwrap();
        let before = fs::read(&session.path).unwrap();
        assert!(session
            .rebind_fresh_delegated_agent("root", "old", /*initial_snapshot*/ None)
            .is_err());
        assert_eq!(fs::read(&session.path).unwrap(), before);
        let (reopened, history) =
            Session::open_by_id_in_root(root.path(), cwd.path(), session.id()).unwrap();
        assert_eq!(reopened.stored_agent_identity().unwrap(), expected_identity);
        assert_eq!(
            reopened.delegated_agent_id().unwrap(),
            Some("restricted-child".into())
        );
        let display: Vec<_> = reopened
            .active_display_history()
            .unwrap()
            .into_iter()
            .map(|row| row.message)
            .collect();
        assert_eq!((history, display), (vec![message.clone()], vec![message]));
    }
}

// Covers: a launch that names an agent resumes a session saved as it under
// its current or exact legacy v1 fingerprint, and, for the built-in lead, an
// earlier lead text, which the daemon reopens under that text; it refuses a
// fingerprint no text has, a session with no stored identity, and, for a
// user's own `lead`, every session of the built-in's texts.
// Owner: session agent identity (launch check).
#[test]
fn a_launch_naming_an_agent_resumes_its_sessions_from_retired_texts() {
    let root = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let catalog = crate::agent::AgentCatalog::discover_with_home(cwd.path(), None).unwrap();
    let lead = &catalog
        .find(crate::agent::LEAD_AGENT_ID)
        .unwrap()
        .definition;
    let mine = crate::agent::parse_definition(
        std::path::Path::new("lead.md"),
        "lead",
        "---\ndescription: mine\n---\nLead my way.\n",
    )
    .unwrap();
    // What a lead created under `lead.md` as of 826672ac0 stored.
    let first_lead = "9abb9f30946253662549ec9ef87e25fa9fa619592b0ff88468556479c47f9123";
    let resumes = |launch: &crate::agent::AgentDefinition, fingerprint: &str| {
        let session =
            Session::create_in_root_with_agent(root.path(), cwd.path(), "lead", fingerprint)
                .unwrap();
        super::validate_launch(&session.path, launch).is_ok()
    };
    let legacy = lead.legacy_v1_fingerprint().unwrap().to_string();
    let unnamed = Session::create_in_root(root.path(), cwd.path()).unwrap();

    assert_eq!(
        [
            resumes(lead, &lead.fingerprint().to_string()),
            resumes(lead, &legacy),
            resumes(lead, first_lead),
            resumes(lead, &"f".repeat(64)),
            super::validate_launch(&unnamed.path, lead).is_ok(),
            resumes(&mine, first_lead),
            resumes(&mine, &mine.fingerprint().to_string()),
        ],
        [true, true, true, false, false, false, true]
    );
}
