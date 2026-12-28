//! The private chat of `b`'s bot, seen by `a`'s agent.

use pretty_assertions::assert_eq;
use rho_protocol::{
    methods::{BotAdd, BotOpen, BotRemove},
    BotAddParams, BotFace, BotOpenParams, BotRemoveParams, LinkGrant,
};
use serde_json::{json, Value};

use super::{Caller, Linked};
use crate::{devices::serve_restartable_bridge, mcp::Sandbox, sessions::settled_job};

// Covers: a linked machine's agent is shown the person's private chat among
// that machine's sessions, or reaches it by its id, while the bot has it or once
// the bot is gone
// Owner: the job list a linked machine reads
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_other_machines_private_chat_is_not_there() {
    let b = Sandbox::new();
    b.set_permission_mode("bypass");
    let b_client = b.start_daemon("fixed").await;
    let served = serve_restartable_bridge(&b).await;
    let linked = Linked::link(b, b_client, served, LinkGrant::default(), Caller::Session).await;
    let add = BotAddParams::new("probe", BotFace::Cat);
    linked.b_client.request::<BotAdd>(&add).await.unwrap();
    let open = BotOpenParams::default();
    let chat = linked.b_client.request::<BotOpen>(&open).await.unwrap();
    let other = linked.b.new_session(&linked.b_client).await;
    // Both are saved, so either could be listed.
    for session in [&chat.session, &other] {
        linked.b.prompt(&linked.b_client, session).await.unwrap();
        settled_job(&linked.b, &linked.b_client, session).await;
    }

    let list = json!({"action": "list", "machine": "b"});
    let listed = linked.ask(list).await.unwrap();
    let listed = listed["sessions"].as_array().unwrap().iter();
    let listed: Vec<&Value> = listed.map(|entry| &entry["session"]).collect();
    let read = |session| json!({"action": "read", "session": format!("b:{session}")});
    let read_it = linked.ask(read(&chat.session)).await.unwrap_err();
    let remove = BotRemoveParams::default();
    linked.b_client.request::<BotRemove>(&remove).await.unwrap();
    let read_the_old = linked.ask(read(&chat.session)).await.unwrap_err();

    assert_eq!(listed, [&json!(format!("b:{other}"))]);
    assert!(read_it.contains("no session b:"), "{read_it}");
    assert_eq!(read_the_old, read_it);
}
