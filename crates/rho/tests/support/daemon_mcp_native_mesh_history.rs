//! Old conversations on a linked machine: `a`'s agent searches `b`'s and
//! reads a passage there (`docs/sessions.md`).

use pretty_assertions::assert_eq;
use rho_protocol::LinkGrant;
use serde_json::{json, Value};

use super::{cut, Linked};

/// The sessions a search found, by the handle a read takes.
fn handles(found: &Value) -> Vec<&str> {
    let sessions = found["sessions"].as_array().unwrap();
    let handles = sessions.iter().map(|group| group["session"].as_str());
    handles.map(Option::unwrap).collect()
}

// Covers: a search of every machine that misses the linked machine's hits,
// gives one a read doesn't find again, or fails with that machine off
// instead of naming it; a search of that machine alone that has this one's;
// one that names none finding another machine's.
// Owner: the native tool's history over two linked daemons.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_agent_searches_a_linked_machines_history() {
    let mut linked = Linked::start(LinkGrant::default()).await;
    let said = json!("the harbor pilot");
    for (sandbox, client) in [(&linked.a, &linked.a_client), (&linked.b, &linked.b_client)] {
        let session = sandbox.new_session(client).await;
        sandbox.prompt_tool_call(client, &session, &said).await;
    }
    let search = |more: Value| {
        let mut search = json!({"action": "search", "query": "harbor pilot", "scope": "all"});
        let fields = search.as_object_mut().unwrap();
        fields.extend(more.as_object().unwrap().clone());
        search
    };

    // `b` builds its index on the first search, and says so until it has.
    let every = linked
        .a
        .poll_until("both sessions found", async || {
            let found = linked.ask(search(json!({"machine": "*"}))).await.unwrap();
            (found["total_sessions"] == 2 && found["still_indexing"].is_null()).then_some(found)
        })
        .await;
    let there = handles(&every)[1].to_owned();
    assert!(there.starts_with("b:"), "{every}");
    assert_eq!(every["not_searched"], Value::Null);
    let excerpt = &every["sessions"][1]["excerpts"][0];

    let read = json!({"action": "read", "session": there, "anchor": excerpt["anchor"]});
    let read = linked.ask(read).await.unwrap();
    assert_eq!(
        (&read["session"], &read["id"], &read["text"]),
        (
            &json!(there),
            &every["sessions"][1]["id"],
            &json!(said.to_string())
        )
    );

    let only_b = linked.ask(search(json!({"machine": "b"}))).await.unwrap();
    assert_eq!(handles(&only_b), [there.as_str()]);
    let here = linked.ask(search(json!({}))).await.unwrap();
    assert_eq!(handles(&here), [handles(&every)[0]]);

    cut(&mut linked).await;
    let without = linked.ask(search(json!({"machine": "*"}))).await.unwrap();
    assert_eq!(handles(&without), handles(&here));
    assert_eq!(without["not_searched"].as_array().unwrap().len(), 1);
}
