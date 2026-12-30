use pretty_assertions::assert_eq;
use rho_sdk::{
    model::{Message, ModelIdentity},
    CompactionState, Revision, SessionId, SessionSnapshot,
};

use crate::{
    display_transcript::{DisplayRow, DisplayTranscript},
    session::{tree::NodeId, SavedAgent, SavedRoot, Session, SessionOrigin},
};
use rho_other_agents::prompt_policy::PromptPolicy;

/// `session` at `revision`, compacted `compactions` times, its conversation
/// opening with `prompt`.
fn snapshot(session: &Session, revision: u64, prompt: &str, compactions: u64) -> SessionSnapshot {
    SessionSnapshot::new(
        SessionId::from_string(session.id().to_owned()).unwrap(),
        Revision::from_u64(revision),
        vec![
            Message::System(prompt.into()),
            Message::user_text(format!("revision {revision}")),
        ],
        ModelIdentity::new("provider", "api", "model"),
        CompactionState::from_parts(compactions, 1, None),
    )
}

fn leaf(session: &Session) -> NodeId {
    session.active_checkpoint_target().unwrap().unwrap().0
}

/// The instructions `session` reopens with, read from its file anew.
fn reopens_with(session: &Session) -> Option<PromptPolicy> {
    let Some(SavedRoot::Own(agent)) = session.root_agent().unwrap() else {
        panic!("the session's own agent");
    };
    agent.prompt
}

// Covers: whichever save first writes a compacted conversation records the
// instructions it moved to, once: not a later save or compaction on the
// same branch, and again on one that starts before it, as the save after a
// refused turn's rollback does, and not ones the session was created with.
// Ones the conversation does not run on are
// never recorded. A reopen runs each branch on its own.
// Owner: session store (instructions).
#[test]
fn a_compactions_first_save_records_the_instructions_it_moved_to() {
    let (root, cwd) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let policy = |text: &str| PromptPolicy::Extend(text.into());
    let created = SavedAgent {
        prompt: Some(policy("old")),
        ..SavedAgent::named("lead", "fingerprint")
    };
    let session =
        Session::create_in_root_as(root.path(), cwd.path(), &created, SessionOrigin::Daemon)
            .unwrap();
    let mut saved = Vec::new();
    let mut save = |revision, prompt: &str, compactions| {
        let snapshot = snapshot(&session, revision, prompt, compactions);
        session.save_snapshot(&snapshot, &[]).unwrap();
        let recorded = session
            .with_session_tree(|tree| {
                let node = tree.node(tree.active_leaf_id().unwrap()).unwrap();
                Ok(node
                    .compaction_facts()
                    .and_then(|facts| facts.instructions.clone()))
            })
            .unwrap();
        saved.push((recorded, reopens_with(&session)));
        leaf(&session)
    };

    let before = save(1, "old prompt", 0);
    session.prepare_instructions(policy("new"), "new prompt".into());
    // The compaction kept the prompt it had, as one of an unchanged history.
    save(2, "old prompt", 1);
    save(3, "new prompt", 2);
    save(4, "new prompt", 2);
    save(5, "new prompt", 3);
    session.set_leaf(&before).unwrap();
    let rolled_back = reopens_with(&session);
    // The agent went back to the text the session was created with.
    session.prepare_instructions(policy("old"), "old prompt".into());
    save(6, "old prompt", 1);
    session.set_leaf(&before).unwrap();
    session.prepare_instructions(policy("new"), "new prompt".into());
    save(7, "new prompt", 1);

    let (old, new) = (|| Some(policy("old")), || Some(policy("new")));
    assert_eq!(
        (rolled_back, saved),
        (
            old(),
            vec![
                (None, old()),
                (None, old()),
                (new(), new()),
                (None, new()),
                (None, new()),
                (None, old()),
                (new(), new()),
            ]
        )
    );
    // Each recorded move shows one line, right after its compaction.
    let rows: Vec<_> = session
        .active_display_history()
        .unwrap()
        .into_iter()
        .filter_map(|row| match row.message {
            Message::System(text) => DisplayTranscript::from_display(&text),
            _ => None,
        })
        .flat_map(|transcript| transcript.0)
        .collect();
    assert!(
        matches!(
            rows.as_slice(),
            [DisplayRow::Compaction(_), DisplayRow::InstructionsUpdated]
        ),
        "{rows:?}"
    );
}
