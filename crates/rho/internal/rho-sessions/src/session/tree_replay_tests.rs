use std::{fs, sync::Arc};

use rho_providers::model::{ContentBlock, Message, ModelIdentity, ToolCall, ToolResult};
use rho_sdk::{CompactionState, Revision, SessionId, SessionSnapshot};
use serde_json::{json, Value};

use crate::session::{
    tree::{SessionTree, StoredStateTransition},
    Session,
};

// Covers: deferred replay must not accept changed state at an unchanged revision,
// or skip base/session/compaction validation after the first delta.
// Owner: session tree loader. Existing full-snapshot checks do not exercise this.
#[test]
fn replay_validates_every_delta_even_when_revision_is_unchanged() {
    let root = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    let first = SessionSnapshot::new(
        SessionId::from_string(session.id().to_owned()).unwrap(),
        Revision::from_u64(1),
        vec![Message::user_text("root")],
        ModelIdentity::new("provider", "api", "model"),
        CompactionState::default(),
    );
    let second = SessionSnapshot::new(
        first.session_id().clone(),
        Revision::from_u64(2),
        vec![Message::user_text("root"), Message::assistant_text("reply")],
        first.provider().clone(),
        CompactionState::default(),
    )
    .with_metadata("context", "kept")
    .with_prompt_cache_key("stable-key");
    session.save_snapshot(&first, first.history()).unwrap();
    session
        .save_snapshot(&second, &second.history()[1..])
        .unwrap();
    session.save_snapshot(&second, &[]).unwrap();
    let tree = SessionTree::load(session.path()).unwrap();
    pretty_assertions::assert_eq!(
        tree.active_state().unwrap().snapshot.as_ref(),
        Some(&second)
    );
    pretty_assertions::assert_eq!(tree.active_state().unwrap().model, second.history());

    let text = fs::read_to_string(session.path()).unwrap();
    let mut lines: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let original = lines.last().unwrap().clone();
    let cases = [
        ("metadata", Value::Null),
        ("metadata", json!({"context": "changed"})),
        ("prompt_cache_key", json!("changed-key")),
        (
            "provider",
            serde_json::to_value(ModelIdentity::new("other", "api", "model")).unwrap(),
        ),
        (
            "appended_history",
            serde_json::to_value(vec![Message::user_text("unexpected")]).unwrap(),
        ),
        ("session_id", json!("wrong-session")),
        ("base_revision", json!(1)),
        ("revision", json!(1)),
        (
            "compaction",
            serde_json::to_value(
                CompactionState::from_parts(1, 0, Some(Revision::from_u64(3)))
                    .with_removed_tokens(4)
                    .with_last_compaction_tokens(8, 4),
            )
            .unwrap(),
        ),
    ];
    for (field, value) in cases {
        let mut node = original.clone();
        node["transition"]["delta"][field] = value;
        *lines.last_mut().unwrap() = node;
        let contents = lines
            .iter()
            .map(|line| serde_json::to_string(line).unwrap())
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(session.path(), format!("{contents}\n")).unwrap();
        assert!(
            SessionTree::load(session.path()).is_err(),
            "accepted corrupt delta field {field}"
        );
        assert!(
            SessionTree::load_indexed(session.path()).is_err(),
            "indexed a corrupt delta field {field}"
        );
    }
}

// Covers: a session read from its file held what each compaction kept, and
// metadata no save changed, once more per node; and sharing them must not
// change a byte of what the next request is built from.
// Owner: session tree loader.
#[test]
fn a_loaded_session_shares_what_its_nodes_repeat() {
    let root = tempfile::tempdir().unwrap();
    let cwd = tempfile::tempdir().unwrap();
    let session = Session::create_in_root(root.path(), cwd.path()).unwrap();
    let call = |id: &str, arguments: &str| {
        Message::Assistant(
            vec![ContentBlock::ToolCall(ToolCall::new(
                id.into(),
                "read".into(),
                serde_json::from_str(arguments).unwrap(),
            ))]
            .into(),
        )
    };
    let result = |id: &str, text: &str| Message::ToolResult(ToolResult::succeeded(id, text).into());
    let at = |revision: u64, history: &[Message], compaction: &CompactionState| {
        SessionSnapshot::new(
            SessionId::from_string(session.id().to_owned()).unwrap(),
            Revision::from_u64(revision),
            history.to_vec(),
            ModelIdentity::new("provider", "api", "model"),
            compaction.clone(),
        )
        .with_metadata("setting", "same")
    };
    let full = [
        Message::user_text("prompt"),
        call("a", r#"{"x":1,"y":2}"#),
        result("a", "long output"),
        call("b", r#"{"x":1,"y":2}"#),
        result("b", "kept output"),
    ];
    let mut elided = full.clone();
    elided[2] = result("a", "stub");
    // Equal as a value, but not the bytes a request would hold.
    elided[3] = call("b", r#"{"y":2,"x":1}"#);
    let none = CompactionState::default();
    let compacted = CompactionState::from_parts(1, 0, Some(Revision::from_u64(4)));
    let saves = [
        at(1, &full[..1], &none),
        at(2, &full[..3], &none),
        at(3, &full, &none),
        at(4, &elided, &compacted),
    ];
    for snapshot in &saves {
        session.save_snapshot(snapshot, &[]).unwrap();
    }

    let tree = SessionTree::load(session.path()).unwrap();
    let nodes: Vec<_> = tree.nodes_in_storage_order().collect();
    for (node, saved) in nodes.iter().zip(&saves) {
        let restored = tree.state_for(node.id()).unwrap().snapshot.unwrap();
        pretty_assertions::assert_eq!(restored.to_json().unwrap(), saved.to_json().unwrap());
    }
    let [StoredStateTransition::Snapshot { snapshot: first }, StoredStateTransition::SnapshotDelta { delta: second }, StoredStateTransition::SnapshotDelta { delta: third }, last] =
        [0, 1, 2, 3].map(|index| nodes[index].transition())
    else {
        panic!("unexpected transitions");
    };
    let last = last.restored_snapshot().unwrap();
    assert!(std::ptr::eq(second.metadata(), third.metadata()));
    let earlier = [
        first.history(),
        second.appended_history(),
        third.appended_history(),
    ]
    .concat();
    let shared: Vec<_> = earlier
        .iter()
        .zip(last.history())
        .map(|pair| match pair {
            (Message::User(old), Message::User(new))
            | (Message::Assistant(old), Message::Assistant(new)) => Arc::ptr_eq(old, new),
            (Message::ToolResult(old), Message::ToolResult(new)) => Arc::ptr_eq(old, new),
            _ => panic!("message kind changed"),
        })
        .collect();
    pretty_assertions::assert_eq!(shared, [true, true, false, false, true]);
}

// Covers: a checkpoint on a rewound branch can copy retained messages from
// several records, but never from a sibling or from another reference. A
// corrupt run must fail instead of restoring a partial history.
// Owner: session tree persistence.
#[test]
fn checkpoint_runs_name_only_inline_ancestors() -> anyhow::Result<()> {
    use crate::session::{
        settled_turn::UserRow,
        snapshot_store::tests::{create_session, snapshot},
        tree::DisplayMarks,
    };
    let (_root, _cwd, session) = create_session();
    let save = |revision, messages: &[&str]| {
        let history = messages
            .iter()
            .map(|text| Message::user_text(*text))
            .collect();
        let saved = snapshot(&session, revision, history);
        let id = session.save_snapshot_node(
            &saved,
            saved.history(),
            DisplayMarks::default(),
            UserRow::Context,
        )?;
        anyhow::Ok((id, saved))
    };
    let root = save(1, &["one", "two"])?;
    let other = save(2, &["one", "two", "sibling", "other"])?;
    session.set_leaf(&root.0)?;
    let first = save(2, &["new", "one", "two"])?;
    let second = save(3, &["last", "new", "one", "two"])?;
    let tree = SessionTree::load(session.path())?;
    let text = fs::read_to_string(session.path())?;
    let (prefix, tail) = text.trim_end().rsplit_once('\n').unwrap();
    let original: Value = serde_json::from_str(tail)?;
    let transition = &original["transition"];
    pretty_assertions::assert_eq!(
        transition["runs"],
        json!([
            {"at":1,"source":first.0,"start":0,"count":1},
            {"at":2,"source":root.0,"start":0,"count":2},
        ])
    );
    // Move both checkpoints out of the resident tail, then switch between
    // them and a sibling whose deltas inherited metadata.
    save(4, &["last", "new", "one", "two", "tail"])?;
    for (id, saved) in [&root, &other, &first, &second] {
        session.set_leaf(id)?;
        let selected = session.session_tree()?;
        pretty_assertions::assert_eq!(
            selected.active_state().unwrap().snapshot.as_ref(),
            Some(saved)
        );
        let state = tree.state_for(id)?;
        pretty_assertions::assert_eq!(state.snapshot.as_ref(), Some(saved));
    }
    let indexed = SessionTree::load_indexed(session.path())?;
    for (id, saved) in [&root, &other, &first, &second] {
        pretty_assertions::assert_eq!(indexed.state_for(id)?.snapshot.as_ref(), Some(saved));
    }
    session.set_leaf(&other.0)?;
    let rewound = fs::read_to_string(session.path())?;
    let suffix = rewound.strip_prefix(&text).unwrap();
    for (key, value) in [
        ("/runs/1/source", json!(other.0)),
        ("/runs/1/source", json!("missing")),
        ("/runs/1/source", json!(first.0)),
        ("/runs/1/start", json!(1)),
        ("/runs/1/at", json!(1)),
        ("/runs/1/count", json!(1)),
        ("/history_len", json!(3)),
    ] {
        let mut bad = original.clone();
        *bad["transition"].pointer_mut(key).unwrap() = value;
        let bytes = format!("{prefix}\n{bad}\n");
        assert!(
            SessionTree::read(bytes.as_bytes(), None, |_| Ok(())).is_err(),
            "accepted {key}"
        );
        // The final selection no longer depends on the corrupt checkpoint.
        fs::write(session.path(), format!("{bytes}{suffix}"))?;
        assert!(
            SessionTree::load_indexed(session.path()).is_err(),
            "indexed {key}"
        );
    }
    Ok(())
}

// Covers: comparing counts or just the header would let a display-only
// checkpoint replace a message on an unselected branch at the same revision.
// Owner: session tree loader, where original sources are still addressable.
#[test]
fn indexed_checkpoint_at_same_revision_must_keep_every_message() -> anyhow::Result<()> {
    use crate::session::snapshot_store::tests::{create_session, snapshot};

    let (_root, cwd, session) = create_session();
    let first = snapshot(
        &session,
        1,
        vec![Message::user_text("one"), Message::user_text("two")],
    );
    session.save_snapshot(&first, first.history())?;
    let root = session.session_tree()?.active_leaf_id().unwrap().clone();
    session.save_snapshot(&first, &[])?;
    let newest = snapshot(&session, 2, vec![Message::user_text("another branch")])
        .with_metadata("setting", "latest");
    session.save_snapshot(&newest, newest.history())?;
    session.set_leaf(&root)?;
    let text = fs::read_to_string(session.path())?;
    let mut lines: Vec<Value> = text
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let inline = snapshot(&session, 1, vec![Message::user_text("two")]);
    lines[2]["transition"] = json!({
        "type": "snapshot_refs", "snapshot": inline, "history_len": 2,
        "runs": [{"at": 0, "source": root, "start": 0, "count": 1}]
    });
    let read = |lines: &[Value]| {
        let contents = lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(session.path(), contents)?;
        SessionTree::load_indexed(session.path())
    };
    let tree = read(&lines)?;
    pretty_assertions::assert_eq!(tree.active_state().unwrap().snapshot.as_ref(), Some(&first));
    assert_eq!(tree.newest_node_metadata("setting"), Some("latest"));
    let summary = tree.summary_record(session.path(), cwd.path())?.summary;
    assert_eq!(summary.last_user_message.as_deref(), Some("two"));
    lines[2]["transition"]["runs"][0]["start"] = json!(1);
    assert!(read(&lines).is_err());
    Ok(())
}
